//! Stream → durable events (`core/session/runner/publish-llm-event.ts`).

use std::sync::Arc;
use std::time::Duration;

use futures::future::{BoxFuture, FutureExt, Shared};
use indexmap::IndexMap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use rally_ai::{LLMEvent, ToolResultValue};
use rally_schema::event::SessionEvent;
use rally_schema::types::{FinishReason, Metadata, ModelRef, SessionError, TokenUsage, ToolContent};
use rally_storage::Database;

use crate::bus::Bus;

const DELTA_BATCH: Duration = Duration::from_millis(100);

#[derive(Debug, Clone)]
pub struct Settlement {
    pub finish: FinishReason,
    pub raw_finish: Option<String>,
    pub native: Option<Metadata>,
    pub tokens: TokenUsage,
    /// What the endpoint reported it charged (`Usage.cost`).
    pub cost: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct StepRecord {
    pub output_started: bool,
    pub provider_failed: bool,
    pub failure: Option<SessionError>,
    pub finish: Option<Settlement>,
    pub needs_continuation: bool,
}

struct ToolSt {
    name: String,
    called: bool,
    settled: bool,
    provider_executed: bool,
    progress: Option<Metadata>,
    /// A bounded excerpt of the streamed arguments, for recovery errors.
    input: Option<InputExcerpt>,
    /// The parser rejected the arguments; the call fails at the next flush.
    malformed: bool,
}

const INPUT_EXCERPT_LIMIT: usize = 2048;

/// `InputExcerpt`: the first `INPUT_EXCERPT_LIMIT` UTF-16 units of the arguments and their full length.
struct InputExcerpt {
    text: String,
    length: usize,
}

fn input_excerpt(value: &str) -> InputExcerpt {
    let units: Vec<u16> = value.encode_utf16().collect();
    let text = if units.len() <= INPUT_EXCERPT_LIMIT { value.to_string() } else { String::from_utf16_lossy(&units[..INPUT_EXCERPT_LIMIT]) };
    InputExcerpt { text, length: units.len() }
}

#[derive(Clone, Copy)]
enum InputFailure {
    Malformed,
    Length,
    Incomplete,
}

/// `inputFailure`: the error for a tool call whose arguments were not executed, with an excerpt of them.
fn input_failure(input: Option<&InputExcerpt>, reason: InputFailure) -> SessionError {
    let (kind, message) = match reason {
        InputFailure::Malformed => (
            "tool.input-json",
            "The tool input could not be parsed as JSON, so the call was not executed. Reissue the call with valid JSON arguments.",
        ),
        InputFailure::Length => (
            "tool.input-incomplete",
            "The tool call was not executed because the output token limit (stop reason: length) was reached before you could complete the arguments. Break large payloads into smaller tool calls and reissue the call with complete arguments.",
        ),
        InputFailure::Incomplete => (
            "tool.input-incomplete",
            "Tool call arguments were not completed and were not executed. Reissue the call with complete arguments.",
        ),
    };
    let Some(input) = input.filter(|i| i.length > 0) else { return SessionError::new(kind, message) };
    let shown = input.text.encode_utf16().count();
    let truncated = if input.length > shown { "\n[truncated]" } else { "" };
    SessionError::new(
        kind,
        format!("{message}\n\nInput excerpt (first {shown} of {} characters):\n{}{truncated}", input.length, input.text),
    )
}

struct Fragment {
    ordinal: u32,
    values: String,
    pending: String,
    timer: bool,
    native: Option<Metadata>,
}

#[derive(Default)]
struct Frags {
    chunks: IndexMap<String, Fragment>,
    next: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Reasoning,
    ToolInput,
}

#[derive(Default)]
struct Inner {
    tools: IndexMap<String, ToolSt>,
    step_started: bool,
    first_token: bool,
    provider_failed: bool,
    output_started: bool,
    failure: Option<SessionError>,
    settlement: Option<Settlement>,
    text: Frags,
    reasoning: Frags,
    tool_input: Frags,
}

impl Inner {
    fn frags(&mut self, k: Kind) -> &mut Frags {
        match k {
            Kind::Text => &mut self.text,
            Kind::Reasoning => &mut self.reasoning,
            Kind::ToolInput => &mut self.tool_input,
        }
    }
}

pub struct Input {
    pub session_id: String,
    pub agent: String,
    pub model: ModelRef,
    pub provider_metadata_key: String,
    pub started: u64,
    pub assistant_message_id: String,
    pub pending_snapshot: Option<BoxFuture<'static, Option<String>>>,
    /// The credential label that will serve this step, when known. Stamped on the assistant message
    /// (`metadata.accountLabel`) so usage can be attributed per account.
    pub account: Option<String>,
}

pub struct Publisher {
    bus: Bus,
    session_id: String,
    agent: String,
    model: ModelRef,
    key: String,
    started: u64,
    pub assistant_message_id: String,
    account: Option<String>,
    snapshot: Option<Shared<BoxFuture<'static, Option<String>>>>,
    inner: Mutex<Inner>,
}

fn die(msg: String) -> anyhow::Error {
    anyhow::anyhow!(msg)
}

fn stringify(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn as_record(v: &Value) -> Metadata {
    match v {
        Value::Object(m) => m.clone(),
        other => {
            let mut m = Map::new();
            m.insert("value".into(), other.clone());
            m
        }
    }
}

fn merge(a: Option<Metadata>, b: Option<Metadata>) -> Option<Metadata> {
    match (a, b) {
        (None, b) => b,
        (a, None) => a,
        (Some(mut a), Some(b)) => {
            a.extend(b);
            Some(a)
        }
    }
}

/// `contentFilterError(summary, reason)`
pub fn content_filter_error(summary: &str, category: Option<&str>, explanation: Option<&str>) -> SessionError {
    let head = match category {
        Some(c) => format!("{summary} ({c})"),
        None => summary.to_string(),
    };
    let message = [Some(head), explanation.map(str::to_string)].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(": ");
    SessionError::new("provider.content-filter", message)
}

/// `SessionUsage.tokens`
pub fn tokens(usage: Option<&rally_ai::Usage>) -> TokenUsage {
    let Some(u) = usage else { return TokenUsage::default() };
    TokenUsage {
        input: u.non_cached_input_tokens.unwrap_or(0),
        output: u.visible_output_tokens(),
        reasoning: u.reasoning_tokens.unwrap_or(0),
        cache: rally_schema::types::CacheUsage {
            read: u.cache_read_input_tokens.unwrap_or(0),
            write: u.cache_write_input_tokens.unwrap_or(0),
        },
    }
}

impl Publisher {
    pub fn new(bus: Bus, input: Input) -> Arc<Publisher> {
        Arc::new(Publisher {
            bus,
            session_id: input.session_id,
            agent: input.agent,
            model: input.model,
            key: input.provider_metadata_key,
            started: input.started,
            assistant_message_id: input.assistant_message_id,
            account: input.account,
            snapshot: input.pending_snapshot.map(|f| f.shared()),
            inner: Mutex::new(Inner::default()),
        })
    }

    fn native(&self, meta: &Option<rally_ai::types::ProviderMetadata>) -> Option<Metadata> {
        meta.as_ref().and_then(|m| m.get(&self.key)).and_then(Value::as_object).cloned()
    }

    fn commit(&self, e: SessionEvent) -> anyhow::Result<()> {
        self.bus.commit_one(e)?;
        Ok(())
    }

    pub fn has_started(&self) -> bool {
        self.inner.lock().step_started
    }

    pub fn has_provider_error(&self) -> bool {
        self.inner.lock().provider_failed
    }

    /// The envelope metadata stamped on `session.step.started`: the credential label that serves this
    /// step, under `accountLabel`. `None` when the provider has no account dimension (one key, no
    /// labels), which keeps such a message byte-identical to what it was before.
    ///
    /// It goes through the envelope rather than the event payload: the projector already stores the
    /// envelope metadata as the assistant message's `metadata`, so no event's wire shape changes.
    fn account_metadata(&self) -> Option<Metadata> {
        let label = self.account.as_ref()?;
        let mut meta = Map::new();
        meta.insert("accountLabel".into(), Value::String(label.clone()));
        Some(meta)
    }

    pub async fn start_assistant(&self) -> anyhow::Result<String> {
        if self.inner.lock().step_started {
            return Ok(self.assistant_message_id.clone());
        }
        let snapshot = match &self.snapshot {
            Some(s) => s.clone().await,
            None => None,
        };
        {
            let mut g = self.inner.lock();
            if g.step_started {
                return Ok(self.assistant_message_id.clone());
            }
            g.step_started = true;
        }
        // `commit_one_with` instead of `commit_one`: this is the one event that creates the assistant
        // message, so it is where the serving account has to be recorded.
        self.bus.commit_one_with(
            SessionEvent::StepStarted {
                session_id: self.session_id.clone(),
                assistant_message_id: self.assistant_message_id.clone(),
                agent: self.agent.clone(),
                model: self.model.clone(),
                snapshot,
                started: self.started,
            },
            self.account_metadata(),
        )?;
        Ok(self.assistant_message_id.clone())
    }

    pub async fn streamed(&self) -> anyhow::Result<()> {
        let id = self.start_assistant().await?;
        self.commit(SessionEvent::StepStreamed { session_id: self.session_id.clone(), assistant_message_id: id })
    }

    fn current_id(&self) -> anyhow::Result<String> {
        if self.inner.lock().step_started {
            Ok(self.assistant_message_id.clone())
        } else {
            Err(die("Tool event before assistant step start".into()))
        }
    }

    // ----- fragments -----

    fn frag_name(k: Kind) -> &'static str {
        match k {
            Kind::Text => "text",
            Kind::Reasoning => "reasoning",
            Kind::ToolInput => "tool input",
        }
    }

    fn frag_start(&self, k: Kind, id: &str, native: Option<Metadata>) -> anyhow::Result<u32> {
        let mut g = self.inner.lock();
        let f = g.frags(k);
        if f.chunks.contains_key(id) {
            return Err(die(format!("Duplicate {} start: {id}", Self::frag_name(k))));
        }
        if k != Kind::ToolInput && !f.chunks.is_empty() {
            return Err(die(format!("{} start before end: {id}", Self::frag_name(k))));
        }
        let ordinal = f.next;
        f.next += 1;
        f.chunks.insert(id.into(), Fragment { ordinal, values: String::new(), pending: String::new(), timer: false, native });
        Ok(ordinal)
    }

    fn publish_delta(&self, k: Kind, id: &str) -> anyhow::Result<()> {
        if k == Kind::ToolInput {
            return Ok(());
        }
        let (value, ordinal) = {
            let mut g = self.inner.lock();
            let Some(c) = g.frags(k).chunks.get_mut(id) else {
                return Err(die(format!("{} delta before start: {id}", Self::frag_name(k))));
            };
            if c.pending.is_empty() {
                return Ok(());
            }
            (std::mem::take(&mut c.pending), c.ordinal)
        };
        let kind = if k == Kind::Text { "session.text.delta" } else { "session.reasoning.delta" };
        self.bus.publish_session_ephemeral(
            &self.session_id,
            kind,
            json!({"sessionID": self.session_id, "assistantMessageID": self.current_id()?, "ordinal": ordinal, "delta": value}),
        );
        Ok(())
    }

    fn frag_append(self: &Arc<Self>, k: Kind, id: &str, value: &str, native: Option<Metadata>) -> anyhow::Result<()> {
        let spawn = {
            let mut g = self.inner.lock();
            let Some(c) = g.frags(k).chunks.get_mut(id) else {
                return Err(die(format!("{} delta before start: {id}", Self::frag_name(k))));
            };
            c.values.push_str(value);
            if k != Kind::ToolInput {
                c.pending.push_str(value);
            }
            if native.is_some() {
                c.native = merge(c.native.take(), native);
            }
            let spawn = !c.pending.is_empty() && !c.timer;
            if spawn {
                c.timer = true;
            }
            spawn
        };
        if spawn {
            let this = self.clone();
            let id = id.to_string();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(DELTA_BATCH).await;
                    let more = {
                        let mut g = this.inner.lock();
                        match g.frags(k).chunks.get(&id) {
                            Some(c) if c.timer && !c.pending.is_empty() => true,
                            _ => false,
                        }
                    };
                    if !more {
                        break;
                    }
                    let _ = this.publish_delta(k, &id);
                }
                if let Some(c) = this.inner.lock().frags(k).chunks.get_mut(&id) {
                    c.timer = false;
                }
            });
        }
        Ok(())
    }

    fn frag_end(&self, k: Kind, id: &str, native: Option<Metadata>, value: Option<String>) -> anyhow::Result<()> {
        {
            let mut g = self.inner.lock();
            let Some(c) = g.frags(k).chunks.get_mut(id) else {
                return Err(die(format!("{} end before start: {id}", Self::frag_name(k))));
            };
            c.timer = false;
        }
        self.publish_delta(k, id)?;
        let frag = self.inner.lock().frags(k).chunks.shift_remove(id).unwrap();
        let text = value.unwrap_or(frag.values);
        let native = if native.is_none() { frag.native } else { merge(frag.native, native) };
        match k {
            Kind::Text => self.commit(SessionEvent::TextEnded {
                session_id: self.session_id.clone(),
                assistant_message_id: self.current_id()?,
                ordinal: frag.ordinal,
                text,
                native,
            }),
            Kind::Reasoning => self.commit(SessionEvent::ReasoningEnded {
                session_id: self.session_id.clone(),
                assistant_message_id: self.current_id()?,
                ordinal: frag.ordinal,
                text,
                native,
            }),
            Kind::ToolInput => {
                match self.inner.lock().tools.get_mut(id) {
                    None => return Err(die(format!("Tool input end before start: {id}"))),
                    // Keep a bounded excerpt for recovery errors; the full argument text is persisted below.
                    Some(t) => t.input = Some(input_excerpt(&text)),
                }
                self.commit(SessionEvent::ToolInputEnded {
                    session_id: self.session_id.clone(),
                    assistant_message_id: self.assistant_message_id.clone(),
                    id: id.into(),
                    text,
                })
            }
        }
    }

    fn frag_has(&self, k: Kind, id: &str) -> bool {
        self.inner.lock().frags(k).chunks.contains_key(id)
    }

    fn publish_pending(&self, k: Kind) -> anyhow::Result<()> {
        let ids: Vec<String> = {
            let mut g = self.inner.lock();
            let f = g.frags(k);
            for c in f.chunks.values_mut() {
                c.timer = false;
            }
            f.chunks.keys().cloned().collect()
        };
        for id in ids {
            self.publish_delta(k, &id)?;
        }
        Ok(())
    }

    fn publish_pending_deltas(&self) -> anyhow::Result<()> {
        self.publish_pending(Kind::Text)?;
        self.publish_pending(Kind::Reasoning)
    }

    fn flush_fragments(&self) -> anyhow::Result<()> {
        for k in [Kind::Text, Kind::Reasoning, Kind::ToolInput] {
            let ids: Vec<String> = self.inner.lock().frags(k).chunks.keys().cloned().collect();
            for id in ids {
                self.frag_end(k, &id, None, None)?;
            }
        }
        Ok(())
    }

    /// Ends open fragments, then fails calls whose arguments did not parse. The finish reason distinguishes
    /// invalid JSON from arguments cut off by the output limit.
    pub fn flush(&self) -> anyhow::Result<()> {
        self.flush_fragments()?;
        let ids: Vec<String> =
            self.inner.lock().tools.iter().filter(|(_, t)| t.malformed && !t.settled).map(|(k, _)| k.clone()).collect();
        for id in ids {
            self.fail_tool_input(&id, InputFailure::Malformed)?;
        }
        Ok(())
    }

    fn fail_tool_input(&self, id: &str, reason: InputFailure) -> anyhow::Result<bool> {
        let error = {
            let g = self.inner.lock();
            let length = g.settlement.as_ref().is_some_and(|s| s.finish == FinishReason::Length);
            input_failure(g.tools.get(id).and_then(|t| t.input.as_ref()), if length { InputFailure::Length } else { reason })
        };
        self.fail_tool(id, error, None)
    }

    /// `failIncompleteTools`: calls whose arguments never completed.
    pub fn fail_incomplete_tools(&self) -> anyhow::Result<()> {
        let ids: Vec<String> =
            self.inner.lock().tools.iter().filter(|(_, t)| !t.called && !t.settled).map(|(k, _)| k.clone()).collect();
        for id in ids {
            self.fail_tool_input(&id, InputFailure::Incomplete)?;
        }
        Ok(())
    }

    // ----- tools -----

    async fn start_tool_input(&self, id: &str, name: &str, provider_executed: bool) -> anyhow::Result<()> {
        if self.inner.lock().tools.contains_key(id) {
            return Err(die(format!("Duplicate tool input start: {id}")));
        }
        self.start_assistant().await?;
        self.inner.lock().tools.insert(
            id.into(),
            ToolSt { name: name.into(), called: false, settled: false, provider_executed, progress: None, input: None, malformed: false },
        );
        self.frag_start(Kind::ToolInput, id, None)?;
        self.publish_pending_deltas()?;
        self.commit(SessionEvent::ToolInputStarted {
            session_id: self.session_id.clone(),
            assistant_message_id: self.assistant_message_id.clone(),
            id: id.into(),
            name: name.into(),
        })
    }

    fn check_name(&self, id: &str, name: &str, what: &str) -> anyhow::Result<()> {
        let g = self.inner.lock();
        let Some(t) = g.tools.get(id) else { return Err(die(format!("{what} before start: {id}"))) };
        if t.name != name {
            return Err(die(format!("{what} name changed for {id}: {} -> {name}", t.name)));
        }
        Ok(())
    }

    fn end_tool_input(&self, id: &str, name: &str, value: Option<String>) -> anyhow::Result<()> {
        self.check_name(id, name, "Tool input")?;
        if !self.frag_has(Kind::ToolInput, id) {
            return Err(die(format!("Duplicate tool input end: {id}")));
        }
        self.frag_end(Kind::ToolInput, id, None, value)
    }

    fn failure_metadata(progress: &Option<Metadata>, metadata: Option<Metadata>) -> Option<Metadata> {
        match (progress.clone(), metadata) {
            (None, m) => m,
            (Some(p), None) => Some(p),
            (Some(mut p), Some(m)) => {
                p.extend(m);
                Some(p)
            }
        }
    }

    pub fn fail_tool(&self, id: &str, error: SessionError, metadata: Option<Metadata>) -> anyhow::Result<bool> {
        let (error, meta, executed) = {
            let mut g = self.inner.lock();
            let Some(t) = g.tools.get_mut(id) else { return Ok(false) };
            if t.settled {
                return Ok(false);
            }
            t.settled = true;
            let child = t.progress.as_ref().and_then(|p| p.get("sessionID")).and_then(Value::as_str).map(str::to_string);
            let error = match child {
                Some(c) if t.name == "subagent" && error.kind == "aborted" => {
                    SessionError { message: format!("{} (sessionID: {c})", error.message), ..error }
                }
                _ => error,
            };
            (error, Self::failure_metadata(&t.progress, metadata), t.provider_executed)
        };
        self.commit(SessionEvent::ToolFailed {
            session_id: self.session_id.clone(),
            assistant_message_id: self.assistant_message_id.clone(),
            id: id.into(),
            error,
            content: None,
            metadata: meta,
            executed,
            native: None,
        })?;
        Ok(true)
    }

    /// mode: "all" | "hosted" | "uncalled"
    pub fn fail_unsettled_tools(&self, error: &SessionError, mode: &str) -> anyhow::Result<bool> {
        let ids: Vec<String> = self
            .inner
            .lock()
            .tools
            .iter()
            .filter(|(_, t)| !(t.settled || (mode == "hosted" && !t.provider_executed) || (mode == "uncalled" && t.called)))
            .map(|(k, _)| k.clone())
            .collect();
        let mut failed = false;
        for id in ids {
            failed = self.fail_tool(&id, error.clone(), None)? || failed;
        }
        Ok(failed)
    }

    pub async fn fail_assistant(&self, error: SessionError) -> anyhow::Result<()> {
        self.flush()?;
        self.fail_unsettled_tools(&error, "uncalled")?;
        self.start_assistant().await?;
        let mut g = self.inner.lock();
        if g.failure.is_none() {
            g.failure = Some(error);
        }
        Ok(())
    }

    pub async fn publish_step_failure(
        &self,
        cost: Option<f64>,
        tokens: Option<TokenUsage>,
        snapshot: Option<String>,
        files: Option<Vec<String>>,
    ) -> anyhow::Result<()> {
        let (failure, settlement) = {
            let g = self.inner.lock();
            (g.failure.clone(), g.settlement.clone())
        };
        let Some(error) = failure else { return Ok(()) };
        let id = self.start_assistant().await?;
        self.commit(SessionEvent::StepFailed {
            session_id: self.session_id.clone(),
            assistant_message_id: id,
            error,
            finish: settlement.as_ref().filter(|s| s.finish == FinishReason::ContentFilter).map(|s| s.finish),
            raw_finish: settlement.as_ref().and_then(|s| s.raw_finish.clone()),
            native: settlement.as_ref().and_then(|s| s.native.clone()),
            cost,
            tokens,
            snapshot,
            files,
        })
    }

    pub fn progress(&self, id: &str, update: Metadata) -> anyhow::Result<()> {
        {
            let mut g = self.inner.lock();
            match g.tools.get_mut(id) {
                Some(t) if t.called && !t.settled => t.progress = Some(update.clone()),
                _ => return Err(die(format!("Tool progress outside running call: {id}"))),
            }
        }
        self.bus.publish_session_ephemeral(
            &self.session_id,
            "session.tool.progress",
            json!({"sessionID": self.session_id, "assistantMessageID": self.assistant_message_id, "id": id, "metadata": update}),
        );
        Ok(())
    }

    /// Terminal success for a locally executed tool.
    pub fn tool_execution(&self, id: &str, name: &str, content: Vec<ToolContent>, metadata: Option<Metadata>) -> anyhow::Result<()> {
        let executed = {
            let mut g = self.inner.lock();
            let Some(t) = g.tools.get_mut(id).filter(|t| t.called) else {
                return Err(die(format!("Tool execution before call: {id}")));
            };
            if t.name != name {
                return Err(die(format!("Tool execution name changed for {id}: {} -> {name}", t.name)));
            }
            if t.settled {
                return Err(die(format!("Duplicate tool execution: {id}")));
            }
            t.settled = true;
            t.provider_executed
        };
        if content.is_empty() {
            return Err(die(format!("Tool execution has no content: {id}")));
        }
        self.commit(SessionEvent::ToolSuccess {
            session_id: self.session_id.clone(),
            assistant_message_id: self.assistant_message_id.clone(),
            id: id.into(),
            content,
            metadata,
            executed,
            native: None,
        })
    }

    pub fn tool_name(&self, id: &str) -> Option<String> {
        self.inner.lock().tools.get(id).map(|t| t.name.clone())
    }

    pub fn record(&self) -> StepRecord {
        let g = self.inner.lock();
        StepRecord {
            output_started: g.output_started,
            provider_failed: g.provider_failed,
            failure: g.failure.clone(),
            finish: g.settlement.clone(),
            needs_continuation: g.tools.values().any(|t| !t.provider_executed && (t.called || t.settled)),
        }
    }

    /// Fold one provider event into durable events.
    /// `session.step.first-token`, once per step: the provider streamed its first output token.
    async fn first_token(&self) -> anyhow::Result<()> {
        {
            let mut g = self.inner.lock();
            if g.first_token {
                return Ok(());
            }
            g.first_token = true;
        }
        let id = self.start_assistant().await?;
        self.commit(SessionEvent::StepFirstToken { session_id: self.session_id.clone(), assistant_message_id: id })
    }

    pub async fn publish(self: &Arc<Self>, event: &LLMEvent) -> anyhow::Result<()> {
        // `beginsOutput`: the events that carry a step's first generated token, matching how the stream counts output.
        if matches!(
            event,
            LLMEvent::TextStart { .. }
                | LLMEvent::ReasoningStart { .. }
                | LLMEvent::ToolInputStart { .. }
                | LLMEvent::ToolInputError { .. }
                | LLMEvent::ToolCall { .. }
        ) {
            self.first_token().await?;
        }
        match event {
            LLMEvent::StepStart { .. } => {
                self.start_assistant().await?;
            }
            LLMEvent::TextStart { id, provider_metadata } => {
                self.inner.lock().output_started = true;
                let ordinal = self.frag_start(Kind::Text, id, self.native(provider_metadata))?;
                self.publish_pending_deltas()?;
                let aid = self.start_assistant().await?;
                self.commit(SessionEvent::TextStarted { session_id: self.session_id.clone(), assistant_message_id: aid, ordinal })?;
            }
            LLMEvent::TextDelta { id, text, provider_metadata } => {
                self.frag_append(Kind::Text, id, text, self.native(provider_metadata))?
            }
            LLMEvent::TextEnd { id, text, provider_metadata } => {
                self.frag_end(Kind::Text, id, self.native(provider_metadata), text.clone())?
            }
            LLMEvent::ReasoningStart { id, provider_metadata } => {
                self.inner.lock().output_started = true;
                let native = self.native(provider_metadata);
                let ordinal = self.frag_start(Kind::Reasoning, id, native.clone())?;
                self.publish_pending_deltas()?;
                let aid = self.start_assistant().await?;
                self.commit(SessionEvent::ReasoningStarted {
                    session_id: self.session_id.clone(),
                    assistant_message_id: aid,
                    ordinal,
                    native,
                })?;
            }
            LLMEvent::ReasoningDelta { id, text, provider_metadata } => {
                self.frag_append(Kind::Reasoning, id, text, self.native(provider_metadata))?
            }
            LLMEvent::ReasoningEnd { id, text, provider_metadata } => {
                self.frag_end(Kind::Reasoning, id, self.native(provider_metadata), text.clone())?
            }
            LLMEvent::ToolInputStart { id, name, provider_executed, .. } => {
                self.inner.lock().output_started = true;
                self.start_tool_input(id, name, *provider_executed == Some(true)).await?;
            }
            LLMEvent::ToolInputDelta { id, name, text, .. } => {
                self.check_name(id, name, "Tool input delta")?;
                if !self.frag_has(Kind::ToolInput, id) {
                    return Err(die(format!("Tool input delta after end: {id}")));
                }
                self.frag_append(Kind::ToolInput, id, text, None)?;
            }
            LLMEvent::ToolInputEnd { id, name, .. } => self.end_tool_input(id, name, None)?,
            LLMEvent::ToolInputError { id, name, raw, .. } => {
                self.inner.lock().output_started = true;
                if !self.inner.lock().tools.contains_key(id) {
                    self.start_tool_input(id, name, false).await?;
                }
                {
                    let g = self.inner.lock();
                    let t = &g.tools[id];
                    if t.called || t.settled {
                        return Err(die(format!("Malformed tool input after call settlement: {id}")));
                    }
                    if &t.name != name {
                        return Err(die(format!("Tool input name changed for {id}: {} -> {name}", t.name)));
                    }
                }
                if self.frag_has(Kind::ToolInput, id) {
                    self.end_tool_input(id, name, Some(raw.clone()))?;
                }
                // The parser's final raw input may differ from streamed deltas; use it for the recovery excerpt.
                // The call fails at the next flush, once the finish reason tells a cut-off from invalid JSON.
                let mut g = self.inner.lock();
                let t = g.tools.get_mut(id).unwrap();
                t.input = Some(input_excerpt(raw));
                t.malformed = true;
            }
            LLMEvent::ToolCall { id, name, input, provider_executed, provider_metadata, .. } => {
                self.inner.lock().output_started = true;
                if !self.inner.lock().tools.contains_key(id) {
                    self.start_tool_input(id, name, *provider_executed == Some(true)).await?;
                }
                if self.frag_has(Kind::ToolInput, id) {
                    self.end_tool_input(id, name, None)?;
                }
                let executed = {
                    let mut g = self.inner.lock();
                    let t = g.tools.get_mut(id).unwrap();
                    if &t.name != name {
                        return Err(die(format!("Tool call name changed for {id}: {} -> {name}", t.name)));
                    }
                    if t.called {
                        return Err(die(format!("Duplicate tool call: {id}")));
                    }
                    t.called = true;
                    t.provider_executed = *provider_executed == Some(true);
                    t.provider_executed
                };
                self.commit(SessionEvent::ToolCalled {
                    session_id: self.session_id.clone(),
                    assistant_message_id: self.assistant_message_id.clone(),
                    id: id.clone(),
                    input: as_record(input),
                    executed,
                    native: self.native(provider_metadata),
                })?;
            }
            LLMEvent::ToolResult { id, name, result, provider_executed, provider_metadata, .. } => {
                let (executed, progress) = {
                    let mut g = self.inner.lock();
                    let Some(t) = g.tools.get_mut(id).filter(|t| t.called) else {
                        return Err(die(format!("Tool result before call: {id}")));
                    };
                    if &t.name != name {
                        return Err(die(format!("Tool result name changed for {id}: {} -> {name}", t.name)));
                    }
                    if t.settled {
                        if matches!(result, ToolResultValue::Error(_)) {
                            return Ok(());
                        }
                        return Err(die(format!("Duplicate tool result: {id}")));
                    }
                    t.settled = true;
                    (*provider_executed == Some(true) || t.provider_executed, t.progress.clone())
                };
                let native = self.native(provider_metadata);
                match result {
                    ToolResultValue::Error(v) => self.commit(SessionEvent::ToolFailed {
                        session_id: self.session_id.clone(),
                        assistant_message_id: self.assistant_message_id.clone(),
                        id: id.clone(),
                        error: SessionError::new("tool.execution", stringify(v)),
                        content: None,
                        metadata: progress,
                        executed,
                        native,
                    })?,
                    other => {
                        let content = match other {
                            ToolResultValue::Content(c) if !c.is_empty() => serde_json::from_value(serde_json::to_value(c)?)
                                .unwrap_or_else(|_| vec![ToolContent::Text { text: stringify(&serde_json::to_value(c).unwrap()) }]),
                            ToolResultValue::Json(v) | ToolResultValue::Text(v) => vec![ToolContent::Text { text: stringify(v) }],
                            ToolResultValue::Content(c) => vec![ToolContent::Text { text: stringify(&serde_json::to_value(c)?) }],
                            ToolResultValue::Error(_) => unreachable!(),
                        };
                        self.commit(SessionEvent::ToolSuccess {
                            session_id: self.session_id.clone(),
                            assistant_message_id: self.assistant_message_id.clone(),
                            id: id.clone(),
                            content,
                            metadata: None,
                            executed,
                            native,
                        })?
                    }
                }
            }
            LLMEvent::ToolError { id, name, message, provider_metadata, .. } => {
                let (executed, progress) = {
                    let mut g = self.inner.lock();
                    let Some(t) = g.tools.get_mut(id).filter(|t| t.called) else {
                        return Err(die(format!("Tool error before call: {id}")));
                    };
                    if &t.name != name {
                        return Err(die(format!("Tool error name changed for {id}: {} -> {name}", t.name)));
                    }
                    if t.settled {
                        return Err(die(format!("Duplicate tool error: {id}")));
                    }
                    t.settled = true;
                    (t.provider_executed, t.progress.clone())
                };
                let kind = if *message == format!("Unknown tool: {name}") { "tool.unknown" } else { "tool.execution" };
                self.commit(SessionEvent::ToolFailed {
                    session_id: self.session_id.clone(),
                    assistant_message_id: self.assistant_message_id.clone(),
                    id: id.clone(),
                    error: SessionError::new(kind, message.clone()),
                    content: None,
                    metadata: progress,
                    executed,
                    native: self.native(provider_metadata),
                })?;
            }
            LLMEvent::StepFinish { reason, usage, provider_metadata, .. } => {
                self.flush_fragments()?;
                {
                    let mut g = self.inner.lock();
                    if g.settlement.is_some() {
                        return Err(die("Duplicate step finish".into()));
                    }
                    g.settlement = Some(Settlement {
                        finish: reason.normalized,
                        raw_finish: reason.raw.clone(),
                        native: self.native(provider_metadata),
                        tokens: tokens(usage.as_ref()),
                        cost: usage.as_ref().and_then(|u| u.cost),
                    });
                }
                if reason.normalized == FinishReason::ContentFilter {
                    self.inner.lock().provider_failed = true;
                    self.fail_assistant(content_filter_error(
                        "Provider blocked the response",
                        reason.category.as_deref(),
                        reason.explanation.as_deref(),
                    ))
                    .await?;
                }
            }
            LLMEvent::Finish { .. } | LLMEvent::Media { .. } | LLMEvent::Compaction(_) => {}
            LLMEvent::ProviderError { message, .. } => {
                self.inner.lock().provider_failed = true;
                self.fail_assistant(SessionError::new("provider.unknown", message.clone())).await?;
            }
        }
        Ok(())
    }
}

// ---------- request accounting (HO-37) ----------
//
// One record per model request, persisted in rally's own kv store (the same SQLite database; no
// parallel store, no schema change). The key is `(session, request id)`, so a retry or a replay
// upserts the same row instead of inflating the totals. Nothing here is model-visible and nothing
// stores prompt text, tool output or a credential value -- only labels and counts.

/// Prefix of every request-accounting row in rally's kv store.
pub const REQUEST_ACCOUNTING_PREFIX: &str = "request-accounting:";
/// Records kept per session; the oldest are pruned on write so the store stays bounded.
pub const REQUEST_ACCOUNTING_MAX_PER_SESSION: usize = 500;
/// Records kept across all sessions. The read below is bounded by it, so no record silently
/// disappears from `--json` once a busy machine writes more than one session's worth.
pub const REQUEST_ACCOUNTING_MAX_TOTAL: usize = 10_000;
/// Rollup of evicted records. Outside `REQUEST_ACCOUNTING_PREFIX`'s key range (`-` sorts before
/// `:`), so it is never read as a record itself. Global key is the prefix; a session's is the
/// prefix plus its id.
pub const REQUEST_ACCOUNTING_ROLLUP_PREFIX: &str = "request-accounting-rollup:";
pub const REQUEST_ACCOUNTING_ROLLUP_KEY: &str = "request-accounting-rollup:";
/// Version of the record shape, so a reader can tell an old row from a new one.
pub const REQUEST_ACCOUNTING_VERSION: u32 = 1;

/// A measurement's provenance. `Missing` and `Unknown` are deliberately distinct from a reported
/// zero: a provider that did not report usage is never treated as having used nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", content = "value", rename_all = "snake_case")]
pub enum Measurement<T> {
    /// The provider (or the session row) reported this value; a reported zero is authoritative.
    Reported(T),
    /// rally derived this value (character estimate, catalog price).
    Estimated(T),
    /// The field exists but its meaning is not established (for example a provider whose input
    /// total may already include cache tokens).
    Unknown,
    /// The source did not provide the field at all.
    Missing,
}

impl<T> Measurement<T> {
    /// The value only when it was reported (a reported zero included).
    pub fn reported(&self) -> Option<&T> {
        match self {
            Measurement::Reported(v) => Some(v),
            _ => None,
        }
    }

    /// The value whatever its provenance (reported or estimated).
    pub fn value(&self) -> Option<&T> {
        match self {
            Measurement::Reported(v) | Measurement::Estimated(v) => Some(v),
            _ => None,
        }
    }

    pub fn is_missing(&self) -> bool {
        matches!(self, Measurement::Missing)
    }
}

/// Absent is the default: a record written before a field existed reads as `Missing`.
impl<T> Default for Measurement<T> {
    fn default() -> Self {
        Measurement::Missing
    }
}

/// Which model request the record describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestPurpose {
    /// The session's own step request.
    Primary,
    /// A compaction summary request (auto, overflow or manual).
    Compaction,
    /// A background summary that is held, not applied.
    Precompute,
    /// Session title generation.
    Title,
    /// Stateless session generation.
    Generate,
    /// A cache-warming ping (a generation whose `UsageRecorded` source is `warming`).
    Warming,
}

/// How the request ended. `Started` is written before the request and is replaced by a terminal
/// state when it finishes; if the process dies mid-request the row stays `Started` instead of
/// disappearing or claiming an outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStatus {
    Started,
    Completed,
    Cancelled,
    Interrupted,
    Failed,
}

/// Where the recorded cost came from, when it can be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PricingSource {
    /// The endpoint reported it (a reported zero included).
    Reported,
    /// rally priced it from the catalog.
    Catalog,
    /// A cost was recorded but its source cannot be told from the session row.
    Unknown,
    /// No cost was recorded.
    None,
}

/// Prompt sizing for one request: what the estimator said, what the provider measured, and the
/// limits derived from them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PromptEstimate {
    /// The measured part the estimator anchored on (the newest usable response's prompt).
    pub anchor_measured: Measurement<u64>,
    /// The estimated part after the anchor.
    pub remainder_estimated: Measurement<u64>,
    /// The total the request was sized with (anchor + remainder).
    pub prompt: Measurement<u64>,
    /// Provider-reported prompt tokens: uncached input + cache read + cache write. Output and
    /// reasoning are separate fields and are never added here.
    pub measured_prompt: Measurement<u64>,
    pub output_limit: Measurement<u64>,
    pub context_limit: Measurement<u64>,
    /// The compaction ceiling for this model, when it has a known window.
    pub ceiling: Measurement<u64>,
}

impl Default for PromptEstimate {
    fn default() -> Self {
        PromptEstimate {
            anchor_measured: Measurement::Missing,
            remainder_estimated: Measurement::Missing,
            prompt: Measurement::Missing,
            measured_prompt: Measurement::Missing,
            output_limit: Measurement::Missing,
            context_limit: Measurement::Missing,
            ceiling: Measurement::Missing,
        }
    }
}

/// Why a compaction ran (or that none did) and whether a background summary was started.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactionAccounting {
    /// `auto`, `overflow` or `manual`, for the compaction that preceded this request or for this
    /// compaction request itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due_reason: Option<String>,
    /// A background summary was started by this step.
    pub precompute_trigger: bool,
}

/// What the request hooks did, in counts only (never content).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HookAccounting {
    pub tools_before: usize,
    pub tools_after: usize,
    pub messages_before: usize,
    pub messages_after: usize,
    pub system_parts_before: usize,
    pub system_parts_after: usize,
    /// A hook renamed or removed advertised tools.
    pub tools_remapped: bool,
    /// A hook supplied the model result, so no model call happened.
    pub result_override: bool,
    /// A `session.http.*` hook wraps the request.
    pub http_hook: bool,
}

/// Token fields exactly as rally's protocol mapping produced them, each with its provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenAccounting {
    pub uncached_input: Measurement<u64>,
    pub cached_input: Measurement<u64>,
    pub cache_creation: Measurement<u64>,
    pub output: Measurement<u64>,
    pub reasoning: Measurement<u64>,
    /// A provider-reported grand total, when a provider gives one. rally's `TokenUsage` has no such
    /// field, so this is `Missing` rather than a sum that could double count the components.
    pub total_reported: Measurement<u64>,
}

impl TokenAccounting {
    pub fn missing() -> Self {
        TokenAccounting {
            uncached_input: Measurement::Missing,
            cached_input: Measurement::Missing,
            cache_creation: Measurement::Missing,
            output: Measurement::Missing,
            reasoning: Measurement::Missing,
            total_reported: Measurement::Missing,
        }
    }

    pub fn unknown() -> Self {
        TokenAccounting {
            uncached_input: Measurement::Unknown,
            cached_input: Measurement::Unknown,
            cache_creation: Measurement::Unknown,
            output: Measurement::Unknown,
            reasoning: Measurement::Unknown,
            total_reported: Measurement::Unknown,
        }
    }

    /// The components are reported as rally mapped them; no field is inferred or normalised.
    pub fn reported(tokens: &TokenUsage) -> Self {
        TokenAccounting {
            uncached_input: Measurement::Reported(tokens.input),
            cached_input: Measurement::Reported(tokens.cache.read),
            cache_creation: Measurement::Reported(tokens.cache.write),
            output: Measurement::Reported(tokens.output),
            reasoning: Measurement::Reported(tokens.reasoning),
            total_reported: Measurement::Missing,
        }
    }

    /// Every component is either present or not; `None` is not a zero.
    pub fn from_optional(tokens: Option<&TokenUsage>) -> Self {
        match tokens {
            Some(t) => Self::reported(t),
            None => Self::missing(),
        }
    }
}

/// What the token fields mean. rally does not normalise provider semantics; where they are not
/// established this says so instead of guessing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenSemantics {
    /// `Some(true)`: input excludes cache tokens. `Some(false)`: input includes them.
    /// `None`: UNKNOWN for this provider.
    pub input_excludes_cache: Option<bool>,
    pub source: String,
}

/// What one record actually covers. A compaction run may sum several model sends, and some fields
/// are unobservable on some paths; both are stated here instead of being silently omitted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Coverage {
    /// Physical model sends this record describes (1 unless sends are summed).
    pub sends: u32,
    /// True when each send has its own record; false when this record sums them.
    pub per_send: bool,
    /// Named fields the writer could not observe (for example `credential`, `tokens`, `cost`).
    pub missing: Vec<String>,
}

impl Default for Coverage {
    fn default() -> Self {
        Coverage { sends: 1, per_send: true, missing: Vec::new() }
    }
}

/// Retry and failover bookkeeping for this request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RetryAccounting {
    /// 1 for the first attempt of this assistant message, incremented per retry.
    pub attempt: u32,
    /// The model the turn was on before a router switch, when this attempt followed one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_from: Option<String>,
    /// This attempt was preceded by a router failover.
    pub router_switch: bool,
}

/// One model request's accounting record. See HO-37 in
/// `plan/harness-optimization/optimization-workstreams.md`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestAccounting {
    pub version: u32,
    /// Stable across retries and replay: `(purpose, session, assistant/message or event id, attempt)`.
    pub request_id: String,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    pub purpose: RequestPurpose,
    pub provider: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// The account label that served the request -- never the credential value.
    pub credential: Measurement<String>,
    pub agent: Measurement<String>,
    pub created: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed: Option<u64>,
    /// Wall time of the whole attempt, including local tool execution (the stream's own end is not
    /// exposed to the runner). Not a provider latency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub status: RequestStatus,
    pub estimate: PromptEstimate,
    pub compaction: CompactionAccounting,
    pub hooks: HookAccounting,
    pub tokens: TokenAccounting,
    pub token_semantics: TokenSemantics,
    /// The cache hit ratio of this request (`crate::usage::cache_hit_ratio`), derived from the
    /// reported token components. `Missing` when the provider reported no cache tokens.
    #[serde(default)]
    pub cache_hit_ratio: Measurement<f64>,
    /// The prompt-cache key the request carried, when the request path recorded one (HO-11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_key: Option<String>,
    /// The policy that chose it: `parent` (the whole subagent family shares one key) or `own`
    /// (a fresh child is keyed on itself; forks and seeds keep the parent's, HO-11).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_key_policy: Option<String>,
    /// The cost the session recorded, when one was recorded (a reported zero is kept as zero).
    pub cost: Measurement<f64>,
    pub pricing: PricingSource,
    /// What the catalog would charge for the reported tokens, when every price is known.
    pub catalog_cost: Measurement<f64>,
    pub retry: RetryAccounting,
    /// What this record covers and what it could not observe.
    pub coverage: Coverage,
}

impl RequestAccounting {
    /// A record with everything unknown; the caller fills what it knows where it knows it.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        request_id: impl Into<String>,
        session_id: impl Into<String>,
        parent_session_id: Option<String>,
        purpose: RequestPurpose,
        provider: impl Into<String>,
        model: impl Into<String>,
        variant: Option<String>,
        created: u64,
    ) -> Self {
        RequestAccounting {
            version: REQUEST_ACCOUNTING_VERSION,
            request_id: request_id.into(),
            session_id: session_id.into(),
            parent_session_id,
            purpose,
            provider: provider.into(),
            model: model.into(),
            variant,
            credential: Measurement::Missing,
            agent: Measurement::Missing,
            created,
            completed: None,
            duration_ms: None,
            status: RequestStatus::Failed,
            estimate: PromptEstimate::default(),
            compaction: CompactionAccounting::default(),
            hooks: HookAccounting::default(),
            tokens: TokenAccounting::missing(),
            token_semantics: TokenSemantics { input_excludes_cache: None, source: "not recorded".into() },
            cache_hit_ratio: Measurement::Missing,
            cache_key: None,
            cache_key_policy: None,
            cost: Measurement::Missing,
            pricing: PricingSource::None,
            catalog_cost: Measurement::Missing,
            retry: RetryAccounting::default(),
            coverage: Coverage::default(),
        }
    }

    pub fn key(&self) -> String {
        format!("{REQUEST_ACCOUNTING_PREFIX}{}:{}", self.session_id, self.request_id)
    }

    /// Finish the record: terminal status, completion time and attempt duration. Also states what
    /// the record covers: the number of sends and the fields that were not observable.
    pub fn finish(&mut self, status: RequestStatus, completed: u64) {
        self.status = status;
        self.completed = Some(completed);
        self.duration_ms = Some(completed.saturating_sub(self.created));
        self.coverage.sends = self.retry.attempt.max(1);
        let mut missing = Vec::new();
        if self.credential.is_missing() {
            missing.push("credential".to_string());
        }
        if !matches!(self.tokens.uncached_input, Measurement::Reported(_)) {
            missing.push("tokens".to_string());
        }
        if self.cost.is_missing() {
            missing.push("cost".to_string());
        }
        if !matches!(self.estimate.measured_prompt, Measurement::Reported(_)) {
            missing.push("measured_prompt".to_string());
        }
        self.coverage.missing = missing;
    }

    /// Fill the measured side from a provider usage report. Components are stored as reported;
    /// output and reasoning are never added to the prompt.
    pub fn measure(&mut self, tokens: &TokenUsage, cost: Option<f64>, catalog_costs: &[crate::usage::Cost]) {
        let priced = catalog_costs
            .iter()
            .any(|c| c.input > 0.0 || c.output > 0.0 || c.cache_read > 0.0 || c.cache_write > 0.0);
        let catalog = priced.then(|| crate::usage::calculate_cost(catalog_costs, tokens));
        self.catalog_cost = catalog.map(Measurement::Estimated).unwrap_or(Measurement::Missing);
        let (cost, source) = classify_cost(cost, catalog);
        self.cost = cost;
        self.pricing = source;
        self.tokens = TokenAccounting::reported(tokens);
        self.estimate.measured_prompt = Measurement::Reported(prompt_tokens(tokens));
        self.cache_hit_ratio = crate::usage::cache_hit_ratio(tokens.cache.read, tokens.cache.write, tokens.input)
            .map(Measurement::Estimated)
            .unwrap_or(Measurement::Missing);
    }

    /// Finish with no usage report: every token field is UNKNOWN, never zero.
    pub fn finish_without_usage(&mut self, status: RequestStatus) {
        self.tokens = TokenAccounting::unknown();
        self.finish(status, rally_schema::id::now_ms());
    }

    /// Derive the cache hit ratio from the reported token components when no writer set it.
    /// Compaction records fill their tokens directly, so this runs at persist time for every
    /// path: a provider that reported no cache token leaves it `Missing`, never zero.
    pub fn fill_cache_hit_ratio(&mut self) {
        if !self.cache_hit_ratio.is_missing() {
            return;
        }
        let (Measurement::Reported(input), Measurement::Reported(read), Measurement::Reported(write)) =
            (&self.tokens.uncached_input, &self.tokens.cached_input, &self.tokens.cache_creation)
        else {
            return;
        };
        self.cache_hit_ratio =
            crate::usage::cache_hit_ratio(*read, *write, *input).map(Measurement::Estimated).unwrap_or(Measurement::Missing);
    }
}

/// Start an auxiliary (title/generate) request record from the request that will be sent. The
/// estimate is a single sum, so the anchor fields stay `Missing`; the output limit and ceiling are
/// rally-computed, so they are `Estimated`, never `Reported`.
#[allow(clippy::too_many_arguments)]
pub fn begin_auxiliary_request(
    request_id: String,
    session_id: String,
    purpose: RequestPurpose,
    model: &ModelRef,
    agent: Option<String>,
    request: &rally_ai::LLMRequest,
    context_limit: Option<u64>,
    ceiling: Option<u64>,
    hooks: HookAccounting,
) -> RequestAccounting {
    let mut record = RequestAccounting::new(
        request_id,
        session_id,
        None,
        purpose,
        model.provider_id.clone(),
        model.id.clone(),
        model.variant.clone(),
        rally_schema::id::now_ms(),
    );
    record.agent = agent.map(Measurement::Reported).unwrap_or(Measurement::Missing);
    record.estimate = PromptEstimate {
        anchor_measured: Measurement::Missing,
        remainder_estimated: Measurement::Missing,
        prompt: Measurement::Estimated(crate::compaction::estimate_request(&request.system, &request.tools, &request.messages)),
        measured_prompt: Measurement::Missing,
        output_limit: request
            .generation
            .as_ref()
            .and_then(|g| g.max_tokens)
            .map(|m| Measurement::Estimated(m.max(0.0) as u64))
            .unwrap_or(Measurement::Missing),
        context_limit: context_limit.map(Measurement::Reported).unwrap_or(Measurement::Missing),
        ceiling: ceiling.map(Measurement::Estimated).unwrap_or(Measurement::Missing),
    };
    record.token_semantics = token_semantics(&request.metadata_key());
    record.hooks = hooks;
    record.retry.attempt = 1;
    record
}

/// Prompt tokens as rally defines them: uncached input plus cache read and cache write. These are
/// disjoint components of the prompt; output and reasoning are not part of it.
pub fn prompt_tokens(tokens: &TokenUsage) -> u64 {
    tokens.input + tokens.cache.read + tokens.cache.write
}

/// Classify a session-recorded cost against a catalog estimate. The session row does not preserve
/// which source produced its cost, so an exact match is `Unknown` rather than a guess.
pub fn classify_cost(recorded: Option<f64>, catalog: Option<f64>) -> (Measurement<f64>, PricingSource) {
    let Some(value) = recorded else {
        return (Measurement::Missing, PricingSource::None);
    };
    // A reported zero is authoritative: a positive catalog price must not overwrite it.
    let source = match catalog {
        // A cost exists but no catalog price does: its origin cannot be told from here.
        None => PricingSource::Unknown,
        Some(catalog) if value == 0.0 && catalog > 0.0 => PricingSource::Reported,
        Some(catalog) if (value - catalog).abs() < 1e-9 => PricingSource::Unknown,
        Some(_) => PricingSource::Reported,
    };
    (Measurement::Reported(value), source)
}

/// Store one record, upserting by `(session, request id)`, then bound the session and global
/// history. Anything evicted is folded into a rollup first, so the report can say what is no
/// longer listed instead of silently reporting less.
pub fn store_request_accounting(db: &Database, record: &RequestAccounting) -> anyhow::Result<()> {
    store_request_accounting_with_caps(db, record, REQUEST_ACCOUNTING_MAX_PER_SESSION, REQUEST_ACCOUNTING_MAX_TOTAL)
}

/// [`store_request_accounting`] with explicit caps (tests simulate a long session or a busy fleet
/// without writing ten thousand rows).
pub fn store_request_accounting_with_caps(
    db: &Database,
    record: &RequestAccounting,
    per_session: usize,
    total: usize,
) -> anyhow::Result<()> {
    db.kv_set(&record.key(), &serde_json::to_value(record)?)?;
    let session_prefix = format!("{REQUEST_ACCOUNTING_PREFIX}{}:", record.session_id);
    let session_rollup = format!("{REQUEST_ACCOUNTING_ROLLUP_PREFIX}{}", record.session_id);
    db.with(|c| {
        if let Some(evicted) =
            rally_storage::projector::prune_kv_prefix(c, &session_prefix, per_session)?
        {
            rally_storage::projector::merge_evicted(c, &session_rollup, &evicted)?;
            rally_storage::projector::merge_evicted(c, REQUEST_ACCOUNTING_ROLLUP_KEY, &evicted)?;
        }
        if let Some(evicted) = rally_storage::projector::prune_kv_prefix(c, REQUEST_ACCOUNTING_PREFIX, total)? {
            rally_storage::projector::merge_evicted(c, REQUEST_ACCOUNTING_ROLLUP_KEY, &evicted)?;
        }
        Ok(())
    })?;
    Ok(())
}

/// The rollup of evicted records: global, or one session's. `None` when nothing was evicted.
pub fn request_accounting_rollup(
    db: &Database,
    session: Option<&str>,
) -> anyhow::Result<Option<rally_storage::projector::Evicted>> {
    let key = match session {
        Some(session) => format!("{REQUEST_ACCOUNTING_ROLLUP_PREFIX}{session}"),
        None => REQUEST_ACCOUNTING_ROLLUP_KEY.to_string(),
    };
    Ok(db.with(|c| rally_storage::projector::evicted_rollup(c, &key))?)
}

/// Read the records, oldest first, filtered by creation time and provider id. The query runs in
/// SQLite over the prefix (never a partial in-memory page), ordered newest-first and bounded by the
/// global cap, so the newest records are always the ones returned. Malformed rows are skipped with
/// a debug log rather than failing the whole report.
pub fn request_accounting_records(
    db: &Database,
    since: Option<u64>,
    provider: Option<&str>,
) -> anyhow::Result<Vec<RequestAccounting>> {
    let prefix = REQUEST_ACCOUNTING_PREFIX;
    let end = format!("{prefix}\u{10FFFF}");
    let since = since.map(|s| s.min(i64::MAX as u64) as i64);
    let provider = provider.map(str::to_ascii_lowercase);
    let rows: Vec<(String, String)> = db.with(|c| {
        let mut s = c.prepare(
            "SELECT key, value FROM kv WHERE key >= ?1 AND key < ?2
               AND (?3 IS NULL OR json_extract(value, '$.created') >= ?3)
               AND (?4 IS NULL OR lower(json_extract(value, '$.provider')) = ?4)
             ORDER BY json_extract(value, '$.created') DESC, key DESC LIMIT ?5",
        )?;
        s.query_map(
            rusqlite::params![prefix, end, since, provider, REQUEST_ACCOUNTING_MAX_TOTAL as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?
        .collect()
    })?;
    let mut out = Vec::new();
    for (key, raw) in rows {
        match serde_json::from_str::<RequestAccounting>(&raw) {
            Ok(record) => out.push(record),
            Err(error) => tracing::debug!(%key, %error, "skipping malformed request accounting record"),
        }
    }
    // Newest-first from SQL, oldest-first for consumers.
    out.reverse();
    out.sort_by(|a, b| (a.created, &a.request_id).cmp(&(b.created, &b.request_id)));
    Ok(out)
}

/// The token semantics recorded with a request. rally maps provider usage into `TokenUsage`
/// (input = non-cached input) and never normalises it further; where the provider's meaning is not
/// established it stays UNKNOWN instead of being guessed. `provider_or_key` is the route metadata
/// key (e.g. `bedrock`) or the catalog provider id (e.g. `amazon-bedrock`).
pub fn token_semantics(provider_or_key: &str) -> TokenSemantics {
    if matches!(provider_or_key, "bedrock" | "amazon-bedrock") {
        TokenSemantics {
            input_excludes_cache: None,
            source: "unknown: Bedrock input total may include cache tokens (audit-core H)".into(),
        }
    } else {
        TokenSemantics {
            input_excludes_cache: Some(true),
            source: "rally TokenUsage mapping (input = non-cached input)".into(),
        }
    }
}

/// Default band for the `estimated / measured` prompt ratio. Outside it, a debug line names both
/// values (HO-10). `RALLY_PROMPT_ESTIMATE_BAND` (or the upstream `OPENCODE_` name) overrides it as
/// `min,max`.
pub const PROMPT_ESTIMATE_BAND: (f64, f64) = (0.8, 1.25);

/// The configured estimate band: [`PROMPT_ESTIMATE_BAND`], overridden by
/// `RALLY_PROMPT_ESTIMATE_BAND=min,max`.
pub fn prompt_estimate_band() -> (f64, f64) {
    let Some(configured) = rally_util::variable::env_var("PROMPT_ESTIMATE_BAND") else { return PROMPT_ESTIMATE_BAND };
    let parsed: Option<Vec<f64>> = configured.split(',').map(|v| v.trim().parse::<f64>().ok()).collect();
    match parsed.as_deref() {
        Some([min, max]) if min.is_finite() && max.is_finite() && *min >= 0.0 && min < max => (*min, *max),
        _ => {
            tracing::warn!(value = %configured, "invalid RALLY_PROMPT_ESTIMATE_BAND; expected min,max");
            PROMPT_ESTIMATE_BAND
        }
    }
}

/// The `estimated / measured` prompt ratio when it is outside `band`, else `None`. A measured
/// zero has no ratio.
pub fn estimate_out_of_band(estimated: u64, measured: u64, band: (f64, f64)) -> Option<f64> {
    if measured == 0 {
        return None;
    }
    let ratio = estimated as f64 / measured as f64;
    (ratio < band.0 || ratio > band.1).then_some(ratio)
}

/// A debug line when the request's estimated prompt is far from what the provider measured, so a
/// bad estimate (a script the character heuristic cannot see) is visible without reading every
/// request. Only a request that has both numbers can leave the band.
fn log_prompt_estimate_band(record: &RequestAccounting) {
    let (Measurement::Estimated(estimated), Measurement::Reported(measured)) =
        (&record.estimate.prompt, &record.estimate.measured_prompt)
    else {
        return;
    };
    let band = prompt_estimate_band();
    let Some(ratio) = estimate_out_of_band(*estimated, *measured, band) else { return };
    tracing::debug!(
        target: "rally::prompt_estimate",
        requestID = %record.request_id,
        sessionID = %record.session_id,
        purpose = ?record.purpose,
        provider = %record.provider,
        model = %record.model,
        estimated = *estimated,
        measured = *measured,
        ratio,
        band = %format!("{}-{}", band.0, band.1),
        "prompt estimate left its configured band"
    );
}

/// Persist one record and write its debug line. Metadata only: no prompt text, no tool output, no
/// credential value.
pub fn persist_request_accounting(db: &Database, record: &RequestAccounting) {
    let mut record = record.clone();
    record.fill_cache_hit_ratio();
    let record = &record;
    if let Err(error) = store_request_accounting(db, record) {
        tracing::warn!(%error, requestID = %record.request_id, "Failed to store request accounting record");
    }
    tracing::debug!(
        target: "rally::request_accounting",
        requestID = %record.request_id,
        sessionID = %record.session_id,
        purpose = ?record.purpose,
        provider = %record.provider,
        model = %record.model,
        status = ?record.status,
        estimatedPrompt = ?record.estimate.prompt,
        measuredPrompt = ?record.estimate.measured_prompt,
        outputLimit = ?record.estimate.output_limit,
        contextLimit = ?record.estimate.context_limit,
        ceiling = ?record.estimate.ceiling,
        cacheHitRatio = ?record.cache_hit_ratio,
        cost = ?record.cost,
        pricing = ?record.pricing,
        "request accounting"
    );
    log_prompt_estimate_band(record);
}

#[cfg(test)]
mod request_accounting_tests {
    use super::*;

    #[test]
    fn measurement_states_are_distinct_including_a_reported_zero() {
        let zero = Measurement::Reported(0u64);
        assert_eq!(zero.reported(), Some(&0));
        assert!(!zero.is_missing());
        assert!(Measurement::<u64>::Missing.is_missing());
        assert!(Measurement::<u64>::Unknown.value().is_none());
        // A reported zero serializes as a value, never as an absent field.
        assert_eq!(serde_json::to_value(zero).unwrap(), serde_json::json!({"state":"reported","value":0}));
        assert_eq!(serde_json::to_value(Measurement::<u64>::Missing).unwrap(), serde_json::json!({"state":"missing"}));
    }

    #[test]
    fn cost_classification_never_turns_a_reported_zero_into_a_catalog_price() {
        assert_eq!(classify_cost(Some(0.0), Some(1.5)), (Measurement::Reported(0.0), PricingSource::Reported));
        assert_eq!(classify_cost(Some(2.0), Some(1.5)), (Measurement::Reported(2.0), PricingSource::Reported));
        // An exact match cannot be attributed from the row alone.
        assert_eq!(classify_cost(Some(1.5), Some(1.5)), (Measurement::Reported(1.5), PricingSource::Unknown));
        assert_eq!(classify_cost(None, Some(1.5)), (Measurement::Missing, PricingSource::None));
    }

    #[test]
    fn prompt_tokens_counts_the_prompt_components_once() {
        let tokens = TokenUsage { input: 10, output: 7, reasoning: 3, cache: rally_schema::types::CacheUsage { read: 5, write: 2 } };
        assert_eq!(prompt_tokens(&tokens), 17);
    }

    #[test]
    fn records_round_trip_and_upsert_by_request_id() {
        let db = Database::memory().unwrap();
        let mut record = RequestAccounting::new(
            "primary:msg_1:1",
            "ses_test",
            None,
            RequestPurpose::Primary,
            "openai",
            "gpt-x",
            None,
            1_000,
        );
        record.agent = Measurement::Reported("build".into());
        record.tokens = TokenAccounting::reported(&TokenUsage { input: 4, output: 2, reasoning: 0, cache: Default::default() });
        record.finish(RequestStatus::Completed, 1_250);
        store_request_accounting(&db, &record).unwrap();
        // The same request id again replaces the row instead of adding one.
        record.status = RequestStatus::Failed;
        store_request_accounting(&db, &record).unwrap();
        let records = request_accounting_records(&db, None, None).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].status, RequestStatus::Failed);
        assert_eq!(records[0].duration_ms, Some(250));
    }

    #[test]
    fn storage_is_bounded_per_session() {
        let db = Database::memory().unwrap();
        for i in 0..(REQUEST_ACCOUNTING_MAX_PER_SESSION + 5) {
            let record = RequestAccounting::new(
                format!("primary:msg_{i}:1"),
                "ses_bounded",
                None,
                RequestPurpose::Primary,
                "openai",
                "gpt-x",
                None,
                i as u64,
            );
            store_request_accounting(&db, &record).unwrap();
        }
        let records = request_accounting_records(&db, None, None).unwrap();
        // The cap is enforced with headroom, so it is never exceeded but need not be exactly hit.
        assert!(!records.is_empty() && records.len() <= REQUEST_ACCOUNTING_MAX_PER_SESSION);
        // The newest are kept and the oldest were pruned.
        assert_eq!(records.last().unwrap().created, (REQUEST_ACCOUNTING_MAX_PER_SESSION + 4) as u64);
        assert!(records.first().unwrap().created > 0);
    }

    #[test]
    fn missing_usage_is_not_a_zero() {
        let empty = TokenAccounting::from_optional(None);
        assert_eq!(empty.uncached_input, Measurement::Missing);
        let reported = TokenAccounting::reported(&TokenUsage::default());
        assert_eq!(reported.uncached_input, Measurement::Reported(0));
    }

    fn record(i: u64, session: &str, cost: f64) -> RequestAccounting {
        let mut r = RequestAccounting::new(
            format!("primary:msg_{i}:1"),
            session,
            None,
            RequestPurpose::Primary,
            "p",
            "m",
            None,
            i,
        );
        r.tokens = TokenAccounting::reported(&TokenUsage {
            input: 10,
            output: 2,
            reasoning: 1,
            cache: rally_schema::types::CacheUsage { read: 3, write: 1 },
        });
        r.cost = Measurement::Reported(cost);
        r.retry.attempt = 1;
        r
    }

    /// A long-running session beyond the per-session cap keeps the newest records and an aggregate
    /// of the evicted ones: reported spend never silently shrinks.
    #[test]
    fn a_long_session_keeps_a_rollup_of_evicted_records() {
        let db = Database::memory().unwrap();
        for i in 0..8u64 {
            store_request_accounting_with_caps(&db, &record(i, "ses_long", 0.5), 5, 100).unwrap();
        }
        let records = request_accounting_records(&db, None, None).unwrap();
        assert_eq!(records.len(), 5);
        let rollup = request_accounting_rollup(&db, None).unwrap().unwrap();
        assert_eq!(rollup.rows, 3);
        assert_eq!(rollup.tokens.get("uncached_input"), Some(&30));
        assert_eq!(rollup.tokens.get("cached_input"), Some(&9));
        assert!((rollup.cost - 1.5).abs() < 1e-9);
        assert_eq!(rollup.sources.get("primary"), Some(&3));
        // The session's own rollup covers the same evictions.
        assert_eq!(request_accounting_rollup(&db, Some("ses_long")).unwrap().unwrap().rows, 3);
        // Nothing was evicted for another session.
        assert!(request_accounting_rollup(&db, Some("ses_other")).unwrap().is_none());
    }

    /// A multi-agent workload (three sessions) beyond the global cap keeps a global rollup that
    /// the per-session cap alone would not produce.
    #[test]
    fn a_multi_agent_workload_keeps_a_global_rollup() {
        let db = Database::memory().unwrap();
        for i in 0..12u64 {
            store_request_accounting_with_caps(&db, &record(i, &format!("ses_{}", i % 3), 1.0), 100, 6).unwrap();
        }
        assert_eq!(request_accounting_records(&db, None, None).unwrap().len(), 6);
        let rollup = request_accounting_rollup(&db, None).unwrap().unwrap();
        assert_eq!(rollup.rows, 6);
        assert!((rollup.cost - 6.0).abs() < 1e-9);
        assert_eq!(rollup.tokens.get("output"), Some(&12));
        // Filters run over the prefix in SQL, so a time window or provider cannot lose the newest rows.
        assert_eq!(request_accounting_records(&db, Some(9), None).unwrap().len(), 3);
        assert_eq!(request_accounting_records(&db, None, Some("p")).unwrap().len(), 6);
        assert!(request_accounting_records(&db, None, Some("other")).unwrap().is_empty());
    }

    /// The cap and the rollup survive a database reopen (a restart) instead of resetting.
    #[test]
    fn a_restart_keeps_records_and_rollup() {
        let path = std::env::temp_dir().join(format!("rally-accounting-restart-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let db = rally_storage::Database::open(&path, path.parent().unwrap()).unwrap();
            for i in 0..8u64 {
                store_request_accounting_with_caps(&db, &record(i, "ses_restart", 0.5), 5, 100).unwrap();
            }
        }
        let db = rally_storage::Database::open(&path, path.parent().unwrap()).unwrap();
        assert_eq!(request_accounting_records(&db, None, None).unwrap().len(), 5);
        assert_eq!(request_accounting_rollup(&db, None).unwrap().unwrap().rows, 3);
        let _ = std::fs::remove_file(&path);
    }

    /// A replayed or retried write of the same request id is one row and evicts nothing.
    #[test]
    fn a_duplicate_request_id_does_not_duplicate_or_evict() {
        let db = Database::memory().unwrap();
        for _ in 0..3 {
            store_request_accounting_with_caps(&db, &record(1, "ses_dup", 0.25), 5, 5).unwrap();
        }
        assert_eq!(request_accounting_records(&db, None, None).unwrap().len(), 1);
        assert!(request_accounting_rollup(&db, None).unwrap().is_none());
    }

    /// The catalog id is `amazon-bedrock` while the route metadata key is `bedrock`; both must
    /// record UNKNOWN semantics rather than a guess.
    #[test]
    fn bedrock_semantics_are_unknown_under_both_ids() {
        for id in ["bedrock", "amazon-bedrock"] {
            let s = token_semantics(id);
            assert_eq!(s.input_excludes_cache, None, "{id}");
        }
        assert_eq!(token_semantics("openai").input_excludes_cache, Some(true));
    }

    /// HO-10: a request that reported cache tokens carries their ratio; one that reported none
    /// carries `Missing`, never a zero ratio.
    #[test]
    fn request_cache_ratio_is_derived_only_from_reported_tokens() {
        let costs = [crate::usage::Cost { input: 1.0, cache_read: 0.1, ..Default::default() }];
        let mut record = RequestAccounting::new("primary:m:1", "s", None, RequestPurpose::Primary, "p", "m", None, 0);
        record.measure(&TokenUsage { input: 131, output: 10, reasoning: 157, cache: Default::default() }, None, &costs);
        assert_eq!(record.cache_hit_ratio, Measurement::Missing, "no cache token was reported");

        let mut record = RequestAccounting::new("primary:m:2", "s", None, RequestPurpose::Primary, "p", "m", None, 0);
        record.measure(
            &TokenUsage { input: 131, output: 10, reasoning: 0, cache: rally_schema::types::CacheUsage { read: 384, write: 0 } },
            None,
            &costs,
        );
        assert_eq!(record.cache_hit_ratio, Measurement::Estimated(384.0 / 515.0));
    }

    /// The compaction path fills its tokens directly (it never calls `measure`), so the ratio is
    /// completed at persist time from the recorded components - and still stays absent for a
    /// provider that reported no cache.
    #[test]
    fn persist_fills_the_cache_ratio_from_recorded_components() {
        let db = Database::memory().unwrap();
        let mut record = RequestAccounting::new("compaction:s:auto:1", "s", None, RequestPurpose::Compaction, "p", "m", None, 0);
        record.tokens = TokenAccounting::reported(&TokenUsage {
            input: 100,
            cache: rally_schema::types::CacheUsage { read: 300, write: 0 },
            ..Default::default()
        });
        persist_request_accounting(&db, &record);
        let stored = &request_accounting_records(&db, None, None).unwrap()[0];
        assert_eq!(stored.cache_hit_ratio, Measurement::Estimated(0.75));

        let mut bare = RequestAccounting::new("compaction:s:auto:2", "s", None, RequestPurpose::Compaction, "p", "m", None, 0);
        bare.tokens = TokenAccounting::reported(&TokenUsage { input: 100, ..Default::default() });
        persist_request_accounting(&db, &bare);
        let stored = request_accounting_records(&db, None, None)
            .unwrap()
            .into_iter()
            .find(|r| r.request_id == "compaction:s:auto:2")
            .unwrap();
        assert_eq!(stored.cache_hit_ratio, Measurement::Missing);
    }

    /// The band flags only ratios outside it, and a measured zero never produces one.
    #[test]
    fn estimate_band_flags_only_outliers() {
        let band = (0.8, 1.25);
        assert_eq!(estimate_out_of_band(100, 100, band), None);
        assert_eq!(estimate_out_of_band(80, 100, band), None, "the lower edge is inside");
        assert_eq!(estimate_out_of_band(125, 100, band), None, "the upper edge is inside");
        assert_eq!(estimate_out_of_band(79, 100, band), Some(0.79));
        assert_eq!(estimate_out_of_band(126, 100, band), Some(1.26));
        assert_eq!(estimate_out_of_band(10, 0, band), None);
    }
}
