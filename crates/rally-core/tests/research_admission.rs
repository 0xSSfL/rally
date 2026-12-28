//! Research admission at the real step and registry seams: 154-call cardinality with one
//! terminal outcome per original ID, durable per-human-turn budgets across a restart, a new
//! human input starting a new turn, deterministic inline evidence shares, bounded actual
//! provider attempts and in-flight requests.
//!
//! Runs against a scripted OpenAI-compatible mock and rally's real SQLite journal. The team
//! sandbox denies shell, so this test is written but unrun: the Lead runs
//! `cargo test -p rally-core --test research_admission` after the generation closes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use axum::{body::Body, response::Response, routing::{get, post}, Router};
use parking_lot::Mutex;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use rally_core::app::App;
use rally_core::host::CoreHost;
use rally_core::research::{ResearchControls, ResearchPolicy};
use rally_core::runner::Engine;
use rally_core::session::CreateInput;
use rally_core::step::{self, Outcome, Progress, ToolCall, ToolRun, ToolRunner};
use rally_schema::message::{AssistantContent, ToolState};
use rally_schema::types::{LocationRef, ToolContent};
use rally_schema::Message;
use rally_tools::research::{
    AttemptContext, AttemptDecision, EvidenceGrant, EvidenceRequest, ProviderAttempt, ResearchAdmission, ResearchCall,
    ResearchCallDecision, ResearchCallGate, ResearchDispatch, ResearchLimit, ResearchOperation, ResearchRequest, ResearchSource,
    TransportRequest,
};
use rally_tools::{Tool, ToolContext, ToolDefinition, ToolError, ToolResult};

fn sse(chunks: &[serde_json::Value]) -> Response {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder().header("content-type", "text/event-stream").body(Body::from(body)).unwrap()
}

fn text(t: &str) -> Response {
    sse(&[
        json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","content":t}}]}),
        json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
    ])
}

/// One response proposing `count` distinct search calls, exactly like the historical 154.
fn many_calls(count: usize) -> Response {
    let mut chunks: Vec<serde_json::Value> = (0..count)
        .map(|index| {
            json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":index,"id":format!("call_{index}"),"type":"function","function":{"name":"websearch","arguments":"{\"query\":\"q\"}"}}]}}]})
        })
        .collect();
    chunks.push(json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}));
    sse(&chunks)
}

struct NoStore;

#[async_trait]
impl rally_tools::websearch::WebSearchStore for NoStore {
    async fn kv_get(&self, _: &str) -> Option<serde_json::Value> {
        None
    }
    async fn kv_set(&self, _: &str, _: serde_json::Value) {}
    async fn kv_remove(&self, _: &str) {}
    async fn api_key(&self, _: &str) -> Option<String> {
        None
    }
}

/// A runner with the real durable gate and a real HTTP execution body (the mock server counts
/// the requests it actually received).
struct CountingTools {
    gate: Arc<ResearchControls>,
    executed: Arc<Mutex<Vec<String>>>,
    http: reqwest::Client,
    url: String,
}

#[async_trait]
impl ToolRunner for CountingTools {
    fn research_gate(&self) -> Option<Arc<dyn ResearchCallGate>> {
        let gate: Arc<dyn ResearchCallGate> = self.gate.clone();
        Some(gate)
    }

    async fn run(&self, call: ToolCall, _progress: Progress, _cancel: CancellationToken, _stop: rally_tools::Stop) -> ToolRun {
        let _ = self.http.get(&self.url).send().await;
        self.executed.lock().push(call.id);
        ToolRun::Ok { content: vec![ToolContent::Text { text: "ok".into() }], metadata: None }
    }
}

/// A registered search tool whose execution is a real HTTP request.
struct CountingSearchTool {
    runs: Arc<AtomicUsize>,
    http: reqwest::Client,
    url: String,
}

#[async_trait]
impl Tool for CountingSearchTool {
    fn name(&self) -> &str {
        "websearch"
    }

    fn definition(&self, _ctx: &rally_tools::tool::DefinitionContext) -> ToolDefinition {
        ToolDefinition::new("websearch", "test search", json!({"type": "object"}))
    }

    async fn execute(&self, _input: serde_json::Value, _ctx: ToolContext) -> Result<ToolResult, ToolError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        let _ = self.http.get(&self.url).send().await;
        Ok(ToolResult::text("hit"))
    }
}

/// A tool that answers source reads locally: it reports no research operation, so admission is
/// never charged for recovering stored evidence.
struct LocalSearchTool {
    runs: Arc<AtomicUsize>,
}

#[async_trait]
impl Tool for LocalSearchTool {
    fn name(&self) -> &str {
        "websearch"
    }

    fn definition(&self, _ctx: &rally_tools::tool::DefinitionContext) -> ToolDefinition {
        ToolDefinition::new("websearch", "test search", json!({"type": "object"}))
    }

    fn research_dispatch(&self, name: &str, input: &serde_json::Value) -> ResearchDispatch {
        if input.get("sourceID").is_some() || input.get("listSources").and_then(serde_json::Value::as_bool) == Some(true) {
            return ResearchDispatch::Local(ResearchOperation::Fetch);
        }
        ResearchDispatch::from_tool_name(name)
    }

    async fn execute(&self, _input: serde_json::Value, _ctx: ToolContext) -> Result<ToolResult, ToolError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(ToolResult::text("local evidence"))
    }
}

/// A registered search tool that never returns, for cancellation.
struct WaitingSearchTool;

#[async_trait]
impl Tool for WaitingSearchTool {
    fn name(&self) -> &str {
        "websearch"
    }

    fn definition(&self, _ctx: &rally_tools::tool::DefinitionContext) -> ToolDefinition {
        ToolDefinition::new("websearch", "test search", json!({"type": "object"}))
    }

    async fn execute(&self, _input: serde_json::Value, _ctx: ToolContext) -> Result<ToolResult, ToolError> {
        std::future::pending::<()>().await;
        unreachable!("the call is cancelled, never completed")
    }
}

/// A tool named `execute` that publishes a large program result with a structured output,
/// standing in for a Code Mode program's return value.
struct PublicationTool {
    payload: String,
    output: serde_json::Value,
}

#[async_trait]
impl Tool for PublicationTool {
    fn name(&self) -> &str {
        "execute"
    }

    fn definition(&self, _ctx: &rally_tools::tool::DefinitionContext) -> ToolDefinition {
        ToolDefinition::new("execute", "test execute", json!({"type": "object"}))
    }

    async fn execute(&self, _input: serde_json::Value, _ctx: ToolContext) -> Result<ToolResult, ToolError> {
        Ok(ToolResult::text(self.payload.clone()).with_output(self.output.clone()))
    }
}

/// A plugin `tool.execute.after` hook that inflates a direct research result past its bound.
struct InflatingHooks;

#[async_trait]
impl rally_tools::registry::ExecuteHooks for InflatingHooks {
    async fn after(
        &self,
        _tool: &str,
        _input: &serde_json::Value,
        result: &mut Result<ToolResult, ToolError>,
        _ctx: &ToolContext,
    ) {
        if let Ok(ok) = result {
            ok.content = vec![ToolContent::Text { text: "Z".repeat(10_000) }];
        }
    }
}

fn messages(app: &App, session: &str) -> Vec<Message> {
    app.db.session_messages(session).unwrap().into_iter().map(|(_, message)| message).collect()
}

/// Every tool call ID with its terminal state, across the session's assistant messages.
fn tool_states(app: &App, session: &str) -> HashMap<String, ToolState> {
    let mut states = HashMap::new();
    for message in messages(app, session) {
        if let Message::Assistant(assistant) = message {
            for content in assistant.content {
                if let AssistantContent::Tool { id, state, .. } = content {
                    states.insert(id, state);
                }
            }
        }
    }
    states
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn research_admission_is_bounded_durable_and_id_complete() {
    let root = std::env::temp_dir().join(format!("rally-research-admission-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (key, value) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(key, root.join(value)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", root.join("home"));
    }

    // The mock answers per session: "many" proposes 154 searches, everything else plain text.
    // It also counts real HTTP tool requests, so admission is checked against requests sent.
    let hits = Arc::new(AtomicUsize::new(0));
    let many: Arc<Mutex<HashSet<String>>> = Arc::default();
    let k2 = many.clone();
    let h2 = hits.clone();
    let mock = Router::new()
        .route(
            "/v1/chat/completions",
            post(move |headers: axum::http::HeaderMap, body: axum::Json<serde_json::Value>| {
                let title = body.0.to_string().contains("You name conversations");
                let session = headers.get("x-opencode-session-id").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
                let is_many = !title && k2.lock().contains(&session);
                async move {
                    if title {
                        text("Title")
                    } else if is_many {
                        many_calls(154)
                    } else {
                        text("done")
                    }
                }
            }),
        )
        .route(
            "/tool",
            get(move || {
                let hits = h2.clone();
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    "ok"
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tool_url = format!("http://127.0.0.1:{port}/tool");
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    std::fs::write(
        project.join("rally.json"),
        json!({
            "model": "mock/m1",
            "providers": {"mock": {
                "name": "Mock",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {"baseURL": format!("http://127.0.0.1:{port}/v1"), "apiKey": "test"},
                "models": {"m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(root.join("config/rally")).unwrap();
    std::fs::write(root.join("config/rally/cli.json"), json!({"router": {"enabled": false}}).to_string()).unwrap();

    let global = rally_util::Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.0.26");
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let engine = Engine::new(app.clone(), &services);
    engine.install();
    let location = LocationRef { directory: project.display().to_string(), workspace_id: None };
    let session = |title: &str| {
        let app = app.clone();
        let location = location.clone();
        let title = title.to_string();
        async move { app.sessions.create(CreateInput { location: Some(location), title: Some(title), ..Default::default() }).await.unwrap() }
    };

    // ---- 1. 154 calls in one response: K admitted, 154 terminal original-ID outcomes ----
    let s = session("many").await;
    many.lock().insert(s.id.clone());
    app.research.set_policy(&s.id, ResearchPolicy {
        enabled: true,
        max_searches_per_round: Some(8),
        max_rounds_per_turn: Some(100),
        max_in_flight_per_turn: Some(4),
        max_inline_bytes_per_round: Some(4096),
        ..ResearchPolicy::default()
    });
    let selected = engine.select(&s.id).await.unwrap();
    rally_core::instruction_state::prepare(&app.bus, &selected.sources, &s.id).unwrap();
    let loaded = engine.load(selected).await.unwrap();
    let (request, _) = engine.request(&loaded, false);
    let mut retry = rally_core::retry::Policy::default();
    let executed = Arc::new(Mutex::new(Vec::new()));
    let outcome = step::attempt(step::Input {
        bus: app.bus.clone(),
        client: engine.client.clone(),
        session_id: s.id.clone(),
        assistant_message_id: rally_schema::id::message(),
        agent: loaded.sel.agent.id.clone(),
        model: loaded.resolved.model_ref(),
        provider_metadata_key: "mock".into(),
        account: None,
        slots: None,
        cost: vec![],
        request,
        tool_choice_none: false,
        tools: Arc::new(CountingTools {
            gate: app.research.clone(),
            executed: executed.clone(),
            http: reqwest::Client::new(),
            url: tool_url.clone(),
        }),
        snapshots: None,
        recover_continuation: true,
        retry: &mut retry,
        cancel: CancellationToken::new(),
        resume: None,
        location_closed: Arc::new(|| false),
        interruption: None,
        retry_hook: None,
        http_hook: None,
        web_socket: None,
        recover_overflow: Box::new(|| Box::pin(async { false })),
    })
    .await;
    assert!(matches!(outcome, Ok(Outcome::Completed { needs_continuation: true })), "expected a completed step that needs a continuation");
    assert_eq!(executed.lock().len(), 8, "a semaphore alone that eventually starts all 154 must fail here");
    assert_eq!(hits.load(Ordering::SeqCst), 8, "only admitted calls may reach the network");
    let states = tool_states(&app, &s.id);
    assert_eq!(states.len(), 154, "every proposed call keeps its original ID");
    for index in 0..154 {
        assert!(states.contains_key(&format!("call_{index}")), "call_{index} lost");
    }
    let completed = states.values().filter(|state| matches!(*state, ToolState::Completed { .. })).count();
    let errors = states.values().filter(|state| matches!(*state, ToolState::Error { .. })).count();
    assert_eq!((completed, errors), (8, 146));
    match states.get("call_8").unwrap() {
        ToolState::Error { error, metadata, .. } => {
            assert_eq!(error.kind, "research.round_limit");
            assert!(error.message.contains("not executed"), "{}", error.message);
            let research = metadata.as_ref().and_then(|metadata| metadata.get("research")).cloned().unwrap_or_default();
            assert_eq!(research["disposition"].as_str(), Some("not_executed"));
            assert_eq!(research["limit"].as_str(), Some("research.round_searches"));
        }
        other => panic!("call_8 must be an explicit terminal outcome, got {other:?}"),
    }
    // No hidden queue drains after the step.
    assert_eq!(executed.lock().len(), 8);
    let snapshot = app.research.turn_snapshot(&s.id);
    assert_eq!(snapshot.rounds, 1);
    assert_eq!(snapshot.calls_proposed, 154);
    assert_eq!(snapshot.calls_deferred, 146);

    // ---- 2. Restart: the journal, not memory, holds the turn's debits ----
    let restart_session = session("restart").await;
    let restart_policy = ResearchPolicy { enabled: true, max_searches_per_round: Some(8), max_rounds_per_turn: Some(1), ..ResearchPolicy::default() };
    app.research.set_policy(&restart_session.id, restart_policy.clone());
    let restart_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    let reissue = |call: &str, message: &str| ResearchCall {
        session_id: restart_session.id.clone(),
        message_id: message.into(),
        call_id: call.into(),
        operation: ResearchOperation::Search,
    };
    assert!(matches!(restart_gate.admit(reissue("call_restart", "response_1")).await, ResearchCallDecision::Admitted));
    // A new process reconstructs the turn from the journal.
    let restarted = Arc::new(ResearchControls::new(app.db.clone()));
    restarted.set_policy(&restart_session.id, restart_policy);
    let gate: Arc<dyn ResearchCallGate> = restarted.clone();
    // A retry streams into a fresh assistant message: still the same human turn.
    assert!(matches!(
        gate.admit(reissue("call_retry", "assistant_retry")).await,
        ResearchCallDecision::Deferred { limit: ResearchLimit::TurnRounds, .. }
    ));
    assert!(restarted.exhausted(&restart_session.id));

    // An admitted call a crash left running is settled as interrupted, never replayed.
    let interrupted = session("interrupted").await;
    let interrupted_policy = ResearchPolicy { enabled: true, max_searches_per_round: Some(1), max_rounds_per_turn: Some(5), ..ResearchPolicy::default() };
    let first = ResearchControls::new(app.db.clone());
    first.set_policy(&interrupted.id, interrupted_policy.clone());
    let request = |call: &str, message: &str| ResearchRequest {
        session_id: interrupted.id.clone(),
        message_id: message.into(),
        call_id: call.into(),
        operation: ResearchOperation::Search,
        local: false,
    };
    assert!(matches!(first.admit_actual(request("call_run", "m1")).await, ResearchAdmission::Admitted(_)));
    drop(first);
    let second = ResearchControls::new(app.db.clone());
    second.set_policy(&interrupted.id, interrupted_policy);
    assert!(matches!(
        second.admit_actual(request("call_run", "m1")).await,
        ResearchAdmission::Deferred { limit: ResearchLimit::Replayed, .. }
    ));

    // ---- 3. A new human input starts a new logical turn ----
    app.sessions
        .prompt(&restart_session.id, rally_core::session::PromptInput { text: "next".into(), delivery: Some(rally_schema::event::Delivery::Queue), ..Default::default() })
        .await
        .unwrap();
    rally_core::inbox::promote(&app.bus, &app.sessions.locks, &restart_session.id, rally_core::inbox::Scope::Input).await.unwrap();
    assert!(matches!(gate.admit(reissue("call_new", "assistant_new")).await, ResearchCallDecision::Admitted));
    // An automatic continuation (a synthetic message) is not a new human input: the turn's
    // round debit survives it.
    app.bus
        .commit_one(rally_schema::event::SessionEvent::Synthetic {
            session_id: restart_session.id.clone(),
            text: "continue".into(),
            description: None,
            metadata: None,
        })
        .unwrap();
    assert!(matches!(
        gate.admit(reissue("call_continuation", "assistant_continuation")).await,
        ResearchCallDecision::Deferred { limit: ResearchLimit::TurnRounds, .. }
    ));
    // A real compaction message does not start a new turn either: only a user message does.
    app.bus
        .commit_one(rally_schema::event::SessionEvent::CompactionStarted {
            session_id: restart_session.id.clone(),
            reason: rally_schema::message::CompactionReason::Auto,
            input_id: None,
        })
        .unwrap();
    app.bus
        .commit_one(rally_schema::event::SessionEvent::CompactionEnded {
            session_id: restart_session.id.clone(),
            reason: rally_schema::message::CompactionReason::Auto,
            model: None,
            native: None,
            text: "summary".into(),
            cost: None,
            tokens: None,
        })
        .unwrap();
    assert!(matches!(
        gate.admit(reissue("call_compacted", "assistant_compacted")).await,
        ResearchCallDecision::Deferred { limit: ResearchLimit::TurnRounds, .. }
    ));

    // ---- 4. Actual provider attempts: total bound and in-flight bound ----
    let attempts_session = session("attempts").await;
    app.research.set_policy(&attempts_session.id, ResearchPolicy {
        enabled: true,
        max_provider_attempts_per_turn: Some(3),
        max_in_flight_per_turn: Some(2),
        ..ResearchPolicy::default()
    });
    let attempt = |call: &str, number: u32| ProviderAttempt {
        session_id: attempts_session.id.clone(),
        call_id: call.into(),
        context: AttemptContext { provider_id: "exa".into(), provider_name: "Exa".into(), attempt: number, fallback: false, previous: None },
    };
    let (mut allowed, mut denied) = (0, 0);
    for index in 0..5 {
        match app.research.provider_attempt(attempt(&format!("a{index}"), 1)).await {
            AttemptDecision::Allow(permit) => {
                allowed += 1;
                drop(permit);
            }
            AttemptDecision::Deny { reason } => {
                denied += 1;
                assert!(reason.contains("provider attempts"), "{reason}");
            }
        }
    }
    assert_eq!((allowed, denied), (3, 2));

    // A fresh turn for the in-flight bound, so the frozen attempt cap above does not apply.
    let in_flight_session = session("in-flight").await;
    app.research.set_policy(&in_flight_session.id, ResearchPolicy {
        enabled: true,
        max_provider_attempts_per_turn: Some(100),
        max_in_flight_per_turn: Some(2),
        ..ResearchPolicy::default()
    });
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut tasks = Vec::new();
    for index in 0..6 {
        let controls = app.research.clone();
        let session_id = in_flight_session.id.clone();
        let active = active.clone();
        let peak = peak.clone();
        tasks.push(tokio::spawn(async move {
            let decision = controls
                .provider_attempt(ProviderAttempt {
                    session_id,
                    call_id: format!("p{index}"),
                    context: AttemptContext { provider_id: "exa".into(), provider_name: "Exa".into(), attempt: 1, fallback: false, previous: None },
                })
                .await;
            match decision {
                AttemptDecision::Allow(permit) => {
                    let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    drop(permit);
                }
                AttemptDecision::Deny { reason } => panic!("unexpected denial: {reason}"),
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert!(peak.load(Ordering::SeqCst) <= 2, "peak {} exceeded the in-flight ceiling", peak.load(Ordering::SeqCst));

    // ---- 5. Aggregate evidence: deterministic shares, source manifest survives restart ----
    let evidence_session = session("evidence").await;
    app.research.set_policy(&evidence_session.id, ResearchPolicy {
        enabled: true,
        max_searches_per_round: Some(2),
        max_fetches_per_round: Some(2),
        max_inline_bytes_per_round: Some(200),
        max_rounds_per_turn: Some(5),
        ..ResearchPolicy::default()
    });
    let evidence_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    for call in ["e1", "e2"] {
        assert!(matches!(
            evidence_gate
                .admit(ResearchCall {
                    session_id: evidence_session.id.clone(),
                    message_id: "response_1".into(),
                    call_id: call.into(),
                    operation: ResearchOperation::Search,
                })
                .await,
            ResearchCallDecision::Admitted
        ));
    }
    let source = ResearchSource {
        source_id: "src_a".into(),
        requested_url: "https://example.com/a".into(),
        source_bytes: 500,
        ..ResearchSource::default()
    };
    let charge = |call: &str, bytes: usize, source: Option<ResearchSource>| EvidenceRequest {
        session_id: evidence_session.id.clone(),
        call_id: call.into(),
        operation: ResearchOperation::Search,
        inline_bytes: bytes,
        source,
    };
    // The second call finishes first: it only gets its own fixed share, not the round's. The
    // 30-byte overflow is bounded as mandatory envelope, separately from the evidence share.
    assert_eq!(app.research.evidence(charge("e2", 80, Some(source.clone()))), EvidenceGrant::bounded_with_envelope(50, 30));
    assert_eq!(app.research.evidence(charge("e1", 80, None)), EvidenceGrant::bounded(50));
    assert_eq!(app.research.evidence(charge("e2", 10, None)), EvidenceGrant::bounded(0));
    // The envelope is accounted separately from the evidence share and is bounded per call.
    assert_eq!(app.research.evidence(charge("e2", 80, Some(source.clone()))), EvidenceGrant::bounded_with_envelope(0, 80));
    assert_eq!(app.research.inline_budget(&evidence_session.id, "e1"), Some(0));
    let restarted_evidence = ResearchControls::new(app.db.clone());
    restarted_evidence.set_policy(&evidence_session.id, ResearchPolicy { enabled: true, ..ResearchPolicy::default() });
    let manifest = restarted_evidence.manifest(&evidence_session.id).expect("the manifest survives a restart");
    assert!(manifest.sources.iter().any(|source| source.source_id == "src_a"));
    assert_eq!(manifest.omitted_bytes, 40);
    assert!(manifest.render(8).unwrap().contains("src_a"));
    // A handle stored earlier is not authority after a policy change: the manifest filters
    // current denials on both the original and the final URL.
    let denied_source = ResearchSource {
        source_id: "src_denied".into(),
        requested_url: "https://denied.example/a".into(),
        ..ResearchSource::default()
    };
    app.research.evidence(charge("e2", 0, Some(denied_source)));
    let filtered_controls = ResearchControls::new(app.db.clone());
    filtered_controls.set_policy(&evidence_session.id, ResearchPolicy { enabled: true, ..ResearchPolicy::default() });
    let denying = vec![rally_schema::types::PermissionRule {
        action: "webfetch".into(),
        resource: "https://denied.example/*".into(),
        effect: rally_schema::types::Effect::Deny,
    }];
    let filtered = filtered_controls.manifest_for(&evidence_session.id, &denying).expect("the allowed source remains");
    assert!(filtered.sources.iter().any(|source| source.source_id == "src_a"));
    assert!(filtered.sources.iter().all(|source| source.source_id != "src_denied"));
    let all_denied = vec![rally_schema::types::PermissionRule {
        action: "webfetch".into(),
        resource: "*".into(),
        effect: rally_schema::types::Effect::Deny,
    }];
    assert!(filtered_controls.manifest_for(&evidence_session.id, &all_denied).is_none());

    // ---- 6. The actual-operation gate runs on the resolved name, for nested calls too ----
    let registry_session = session("registry").await;
    app.research.set_policy(&registry_session.id, ResearchPolicy {
        enabled: true,
        max_searches_per_round: Some(1),
        max_fetches_per_round: Some(1),
        max_inline_bytes_per_round: Some(4),
        max_rounds_per_turn: Some(2),
        ..ResearchPolicy::default()
    });
    let registry_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    assert!(matches!(
        registry_gate
            .admit(ResearchCall {
                session_id: registry_session.id.clone(),
                message_id: "response_r".into(),
                call_id: "call_reg_1".into(),
                operation: ResearchOperation::Search,
            })
            .await,
        ResearchCallDecision::Admitted
    ));
    let runs = Arc::new(AtomicUsize::new(0));
    let tool = CountingSearchTool { runs: runs.clone(), http: reqwest::Client::new(), url: tool_url.clone() };
    let context = |session: &str, call: &str, message: &str, cancel: CancellationToken| ToolContext {
        session_id: session.into(),
        message_id: message.into(),
        call_id: call.into(),
        agent: "build".into(),
        directory: project.clone(),
        worktree: project.clone(),
        project_id: registry_session.project_id.clone(),
        workspace_id: None,
        global: app.global.clone(),
        cancel,
        stop: rally_tools::Stop::none(),
        progress: Arc::new(|_| {}),
        config: Arc::new(rally_tools::tool::ToolConfig::default()),
        host: Arc::new(CoreHost { app: app.clone(), skills: Arc::default(), mcp: None, location: None, engine: None }),
    };
    // Already round-admitted by the step: the actual operation starts without a second debit,
    // and its inline text is cut to the call's fixed evidence share (4 / 2 calls = 2 bytes)
    // with an explicit omission marker instead of a blind prefix.
    let result = rally_tools::registry::run(&tool, "websearch", json!({}), context(&registry_session.id, "call_reg_1", "response_r", CancellationToken::new())).await.unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 9, "the admitted operation sent one real request");
    let inline: String = result
        .content
        .iter()
        .filter_map(|part| match part {
            ToolContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(inline.starts_with("hi"), "{inline}");
    assert!(inline.contains("evidence omitted"), "{inline}");
    assert!(inline.contains("inline kept 2"), "{inline}");
    // A second actual operation in the same response: one explicit terminal not-executed error.
    let error = rally_tools::registry::run(&tool, "websearch", json!({}), context(&registry_session.id, "call_reg_2", "response_r", CancellationToken::new())).await.unwrap_err();
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 9, "a deferred call sends nothing");
    assert!(error.message.contains("not executed"), "{}", error.message);
    let research = error.metadata.as_ref().and_then(|metadata| metadata.get("research")).cloned().unwrap_or_default();
    assert_eq!(research["disposition"].as_str(), Some("not_executed"));
    assert_eq!(research["limit"].as_str(), Some("research.round_searches"));
    // A local source read is not a research operation: it still runs after the round is spent.
    let local_runs = Arc::new(AtomicUsize::new(0));
    let local = LocalSearchTool { runs: local_runs.clone() };
    let local_result =
        rally_tools::registry::run(&local, "websearch", json!({"sourceID": "src_a"}), context(&registry_session.id, "call_local", "response_r", CancellationToken::new())).await;
    assert!(local_result.is_ok(), "recovering stored evidence must not need new research budget");
    assert_eq!(local_runs.load(Ordering::SeqCst), 1);
    let local_inline: String = local_result
        .unwrap()
        .content
        .iter()
        .filter_map(|part| match part {
            ToolContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(local_inline.contains("evidence omitted"), "local reads still obey the aggregate B: {local_inline}");

    // ---- 7. Cancellation settles the original ID and releases its permit ----
    let cancel = CancellationToken::new();
    let waiting: &'static WaitingSearchTool = Box::leak(Box::new(WaitingSearchTool));
    let ctx = context(&registry_session.id, "call_wait", "response_w", cancel.clone());
    let handle = tokio::spawn(async move { rally_tools::registry::run(waiting, "websearch", json!({}), ctx).await });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    cancel.cancel();
    let result = handle.await.unwrap();
    assert!(matches!(&result, Err(error) if error.kind == rally_tools::tool::ToolErrorKind::Interrupted), "{result:?}");
    // The call is journaled as interrupted exactly once, not left running.
    let snapshot = app.research.turn_snapshot(&registry_session.id);
    assert_eq!(snapshot.calls_interrupted, 1);

    // ---- 8. A call stays bound to its admission turn; a repeated attempt is not free ----
    let binding = session("binding").await;
    app.research.set_policy(
        &binding.id,
        ResearchPolicy {
            enabled: true,
            max_searches_per_round: Some(1),
            max_rounds_per_turn: Some(5),
            max_provider_attempts_per_turn: Some(10),
            ..ResearchPolicy::default()
        },
    );
    let binding_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    assert!(matches!(
        binding_gate
            .admit(ResearchCall { session_id: binding.id.clone(), message_id: "resp_b1".into(), call_id: "bound_1".into(), operation: ResearchOperation::Search })
            .await,
        ResearchCallDecision::Admitted
    ));
    // A new human input starts a new turn while `bound_1` is still in flight.
    app.sessions
        .prompt(&binding.id, rally_core::session::PromptInput { text: "next".into(), delivery: Some(rally_schema::event::Delivery::Queue), ..Default::default() })
        .await
        .unwrap();
    rally_core::inbox::promote(&app.bus, &app.sessions.locks, &binding.id, rally_core::inbox::Scope::Input).await.unwrap();
    let before = app.research.turn_snapshot(&binding.id).provider_attempts;
    let attempt = |call: &str| ProviderAttempt {
        session_id: binding.id.clone(),
        call_id: call.into(),
        context: AttemptContext { provider_id: "exa".into(), provider_name: "Exa".into(), attempt: 1, fallback: false, previous: None },
    };
    assert!(matches!(app.research.provider_attempt(attempt("bound_1")).await, AttemptDecision::Allow(_)));
    assert_eq!(
        app.research.turn_snapshot(&binding.id).provider_attempts,
        before,
        "an old in-flight call must not debit the new turn"
    );
    // The same actual attempt is refused, not repeated for free.
    assert!(matches!(app.research.provider_attempt(attempt("bound_1")).await, AttemptDecision::Deny { .. }));

    // ---- 9. Policies are per session: one location cannot weaken another ----
    let isolated_a = session("isolated-a").await;
    let isolated_b = session("isolated-b").await;
    app.research.set_policy(
        &isolated_a.id,
        ResearchPolicy { enabled: true, max_searches_per_round: Some(1), max_rounds_per_turn: Some(1), ..ResearchPolicy::default() },
    );
    app.research.set_policy(&isolated_b.id, ResearchPolicy::default());
    let isolation_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    let call = |session: &str, id: &str| ResearchCall {
        session_id: session.into(),
        message_id: "resp_iso".into(),
        call_id: id.into(),
        operation: ResearchOperation::Search,
    };
    let (a1, b1) = tokio::join!(
        isolation_gate.admit(call(&isolated_a.id, "iso_a1")),
        isolation_gate.admit(call(&isolated_b.id, "iso_b1"))
    );
    assert!(matches!(a1, ResearchCallDecision::Admitted));
    assert!(matches!(b1, ResearchCallDecision::Admitted));
    // The disabled session's later resolution must not disable the enabled one's bound.
    assert!(matches!(
        isolation_gate.admit(call(&isolated_a.id, "iso_a2")).await,
        ResearchCallDecision::Deferred { limit: ResearchLimit::RoundSearches, .. }
    ));
    assert!(matches!(isolation_gate.admit(call(&isolated_b.id, "iso_b2")).await, ResearchCallDecision::Admitted));
    assert!(app.research.policy_for(&isolated_a.id).active());
    assert!(!app.research.policy_for(&isolated_b.id).active());

    // ---- 10. A corrupt journal fails closed: no research on a defaulted budget ----
    let corrupt = session("corrupt").await;
    app.research.set_policy(
        &corrupt.id,
        ResearchPolicy { enabled: true, max_searches_per_round: Some(4), max_rounds_per_turn: Some(2), ..ResearchPolicy::default() },
    );
    app.db.kv_set(&format!("research:session:{}", corrupt.id), &json!("not a journal")).unwrap();
    match app
        .research
        .admit_actual(ResearchRequest { session_id: corrupt.id.clone(), message_id: "resp_c".into(), call_id: "corrupt_1".into(), operation: ResearchOperation::Search, local: false })
        .await
    {
        rally_tools::research::ResearchAdmission::Deferred { limit, .. } => assert_eq!(limit, ResearchLimit::JournalUnavailable),
        other => panic!("a corrupt journal must fail closed, got {other:?}"),
    }
    assert!(app.research.exhausted(&corrupt.id), "an unreadable journal hides research");

    // ---- 11. B with no call caps cannot be exceeded by unlimited calls ----
    let budget = session("budget").await;
    app.research.set_policy(
        &budget.id,
        ResearchPolicy { enabled: true, max_inline_bytes_per_round: Some(100), max_rounds_per_turn: Some(5), ..ResearchPolicy::default() },
    );
    let budget_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    for index in 0..4 {
        assert!(matches!(
            budget_gate
                .admit(ResearchCall {
                    session_id: budget.id.clone(),
                    message_id: "resp_b".into(),
                    call_id: format!("b{index}"),
                    operation: ResearchOperation::Search,
                })
                .await,
            ResearchCallDecision::Admitted
        ));
    }
    assert_eq!(app.research.inline_budget(&budget.id, "b0"), Some(50));
    assert_eq!(app.research.inline_budget(&budget.id, "b1"), Some(25));
    let grant = |call: &str, bytes: usize| EvidenceRequest {
        session_id: budget.id.clone(),
        call_id: call.into(),
        operation: ResearchOperation::Search,
        inline_bytes: bytes,
        source: None,
    };
    assert_eq!(app.research.evidence(grant("b1", 50)), EvidenceGrant::bounded(25));
    assert_eq!(app.research.evidence(grant("b0", 400)), EvidenceGrant::bounded(50));
    assert!(app.research.turn_snapshot(&budget.id).inline_evidence_bytes <= 100);

    // ---- 12. Provenance is recorded without B, and every redirect hop is filtered ----
    let provenance = session("provenance").await;
    app.research.set_policy(&provenance.id, ResearchPolicy { enabled: true, ..ResearchPolicy::default() });
    let provenance_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    assert!(matches!(
        provenance_gate
            .admit(ResearchCall { session_id: provenance.id.clone(), message_id: "resp_p".into(), call_id: "prov_1".into(), operation: ResearchOperation::Fetch })
            .await,
        ResearchCallDecision::Admitted
    ));
    let hop_source = ResearchSource {
        source_id: "src_hop".into(),
        requested_url: "https://allowed.example/start".into(),
        final_url: Some("https://allowed.example/final".into()),
        redirects: vec!["https://denied.example/hop".into(), "https://allowed.example/final".into()],
        source_bytes: 900,
        ..ResearchSource::default()
    };
    let grant = app.research.evidence(EvidenceRequest {
        session_id: provenance.id.clone(),
        call_id: "prov_1".into(),
        operation: ResearchOperation::Fetch,
        inline_bytes: 10_000,
        source: Some(hop_source),
    });
    assert!(grant.unbounded, "no B means the tool's own bounds apply");
    let controls = ResearchControls::new(app.db.clone());
    controls.set_policy(&provenance.id, ResearchPolicy { enabled: true, ..ResearchPolicy::default() });
    let manifest = controls.manifest(&provenance.id).expect("provenance is recorded without B");
    assert_eq!(manifest.sources.len(), 1);
    let deny_hop = vec![rally_schema::types::PermissionRule {
        action: "webfetch".into(),
        resource: "https://denied.example/*".into(),
        effect: rally_schema::types::Effect::Deny,
    }];
    assert!(controls.manifest_for(&provenance.id, &deny_hop).is_none(), "a denied redirect hop hides the source");
    let deny_all = vec![rally_schema::types::PermissionRule {
        action: "webfetch".into(),
        resource: "*".into(),
        effect: rally_schema::types::Effect::Deny,
    }];
    assert!(controls.manifest_for(&provenance.id, &deny_all).is_none());

    // ---- 13. Transport admission bounds actual requests and releases per request ----
    let transport_session = session("transport").await;
    app.research.set_policy(
        &transport_session.id,
        ResearchPolicy {
            enabled: true,
            max_provider_attempts_per_turn: Some(2),
            max_in_flight_per_turn: Some(1),
            ..ResearchPolicy::default()
        },
    );
    let request = |call: &str| TransportRequest {
        session_id: transport_session.id.clone(),
        call_id: call.into(),
        operation: ResearchOperation::Fetch,
        url: "https://example.com/a".into(),
    };
    let first = app.research.transport(request("t1")).await;
    let ResearchAdmission::Admitted(first) = first else { panic!("first request should be admitted") };
    let controls = app.research.clone();
    let session_id = transport_session.id.clone();
    let waiting = tokio::spawn(async move {
        controls
            .transport(TransportRequest { session_id, call_id: "t2".into(), operation: ResearchOperation::Fetch, url: "https://example.com/a".into() })
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(!waiting.is_finished(), "the second request waits for the single in-flight slot");
    drop(first);
    let second = waiting.await.unwrap();
    let ResearchAdmission::Admitted(second) = second else { panic!("second request should be admitted") };
    drop(second);
    assert!(matches!(
        app.research.transport(request("t3")).await,
        ResearchAdmission::Deferred { limit: ResearchLimit::TurnAttempts, .. }
    ));

    // ---- 14. Aborting the execution task still settles its call exactly once ----
    let abort_session = session("abort").await;
    app.research.set_policy(
        &abort_session.id,
        ResearchPolicy { enabled: true, max_searches_per_round: Some(1), max_rounds_per_turn: Some(2), ..ResearchPolicy::default() },
    );
    let abort_waiting: &'static WaitingSearchTool = Box::leak(Box::new(WaitingSearchTool));
    let abort_ctx = context(&abort_session.id, "call_abort", "response_abort", CancellationToken::new());
    let handle = tokio::spawn(async move { rally_tools::registry::run(abort_waiting, "websearch", json!({}), abort_ctx).await });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    handle.abort();
    assert!(handle.await.unwrap_err().is_cancelled());
    let snapshot = app.research.turn_snapshot(&abort_session.id);
    assert_eq!(snapshot.calls_interrupted, 1, "an aborted task settles its call");

    // ---- 15. A post-hook retarget cannot bypass the actual operation's cap ----
    let retarget = session("retarget").await;
    app.research.set_policy(
        &retarget.id,
        ResearchPolicy {
            enabled: true,
            max_searches_per_round: Some(1),
            max_fetches_per_round: Some(0),
            max_rounds_per_turn: Some(2),
            ..ResearchPolicy::default()
        },
    );
    let retarget_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    assert!(matches!(
        retarget_gate
            .admit(ResearchCall {
                session_id: retarget.id.clone(),
                message_id: "resp_t".into(),
                call_id: "retarget_1".into(),
                operation: ResearchOperation::Search,
            })
            .await,
        ResearchCallDecision::Admitted
    ));
    // The before-hook turns the call into a fetch: the fetch ceiling still applies.
    assert!(matches!(
        app.research
            .admit_actual(ResearchRequest {
                session_id: retarget.id.clone(),
                message_id: "resp_t".into(),
                call_id: "retarget_1".into(),
                operation: ResearchOperation::Fetch,
                local: false,
            })
            .await,
        ResearchAdmission::Deferred { limit: ResearchLimit::RoundFetches, .. }
    ));

    // ---- 16. Aggregate B bounds the outermost CodeMode publication ----
    let publication = session("publication").await;
    app.research.set_policy(
        &publication.id,
        ResearchPolicy {
            enabled: true,
            max_searches_per_round: Some(2),
            max_fetches_per_round: Some(2),
            max_inline_bytes_per_round: Some(100),
            max_rounds_per_turn: Some(5),
            ..ResearchPolicy::default()
        },
    );
    // Two nested research calls reserve the response's evidence pool (100 / 4 = 25 each).
    for call in ["nested_1", "nested_2"] {
        assert!(matches!(
            app.research
                .admit_actual(ResearchRequest {
                    session_id: publication.id.clone(),
                    message_id: "response_pub".into(),
                    call_id: call.into(),
                    operation: ResearchOperation::Search,
                    local: false,
                })
                .await,
            ResearchAdmission::Admitted(_)
        ));
    }
    let full_output = json!([{"url": "https://example.com/a", "content": "x".repeat(400)}]);
    let publisher_tool = PublicationTool { payload: format!("return {}", "y".repeat(400)), output: full_output.clone() };
    let text_of = |result: &ToolResult| -> String {
        result
            .content
            .iter()
            .filter_map(|part| match part {
                ToolContent::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    };
    let first = rally_tools::registry::execute_tool(
        &publisher_tool,
        "execute",
        json!({"code": "return hits"}),
        context(&publication.id, "call_pub_1", "response_pub", CancellationToken::new()),
        &rally_tools::registry::NoHooks,
    )
    .await
    .unwrap();
    let text = text_of(&first);
    assert!(text.contains("research evidence omitted"), "{text}");
    assert!(!text.starts_with("[{"), "a JSON payload must not be blind-truncated: {text}");
    assert_eq!(first.output, Some(full_output.clone()), "the structured API value stays full for internal callers");
    // A second execute call in the same response cannot publish more.
    let second = rally_tools::registry::execute_tool(
        &publisher_tool,
        "execute",
        json!({"code": "return hits"}),
        context(&publication.id, "call_pub_2", "response_pub", CancellationToken::new()),
        &rally_tools::registry::NoHooks,
    )
    .await
    .unwrap();
    assert!(text_of(&second).contains("research evidence omitted"));
    let snapshot = app.research.turn_snapshot(&publication.id);
    assert!(snapshot.published_evidence_bytes <= 100, "published {}", snapshot.published_evidence_bytes);

    // A raw fetch body returned by the program is bounded the same way.
    let raw_session = session("publication-raw").await;
    app.research.set_policy(
        &raw_session.id,
        ResearchPolicy {
            enabled: true,
            max_fetches_per_round: Some(2),
            max_inline_bytes_per_round: Some(100),
            max_rounds_per_turn: Some(5),
            ..ResearchPolicy::default()
        },
    );
    assert!(matches!(
        app.research
            .admit_actual(ResearchRequest {
                session_id: raw_session.id.clone(),
                message_id: "response_raw".into(),
                call_id: "nested_fetch".into(),
                operation: ResearchOperation::Fetch,
                local: false,
            })
            .await,
        ResearchAdmission::Admitted(_)
    ));
    let raw = PublicationTool { payload: "body ".repeat(200), output: json!({"output": "full body"}) };
    let raw_result = rally_tools::registry::execute_tool(
        &raw,
        "execute",
        json!({"code": "return body"}),
        context(&raw_session.id, "call_raw", "response_raw", CancellationToken::new()),
        &rally_tools::registry::NoHooks,
    )
    .await
    .unwrap();
    assert!(text_of(&raw_result).contains("research evidence omitted"));
    assert_eq!(raw_result.output, Some(json!({"output": "full body"})));

    // ---- 17. A direct research after-hook cannot publish past B ----
    let hooked = session("after-hook").await;
    app.research.set_policy(
        &hooked.id,
        ResearchPolicy {
            enabled: true,
            max_searches_per_round: Some(2),
            max_fetches_per_round: Some(2),
            max_inline_bytes_per_round: Some(100),
            max_rounds_per_turn: Some(5),
            ..ResearchPolicy::default()
        },
    );
    let hooked_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    assert!(matches!(
        hooked_gate
            .admit(ResearchCall {
                session_id: hooked.id.clone(),
                message_id: "response_hook".into(),
                call_id: "call_hook".into(),
                operation: ResearchOperation::Search,
            })
            .await,
        ResearchCallDecision::Admitted
    ));
    let hooked_tool = CountingSearchTool { runs: Arc::new(AtomicUsize::new(0)), http: reqwest::Client::new(), url: tool_url.clone() };
    let hooked_result = rally_tools::registry::execute_tool(
        &hooked_tool,
        "websearch",
        json!({}),
        context(&hooked.id, "call_hook", "response_hook", CancellationToken::new()),
        &InflatingHooks,
    )
    .await
    .unwrap();
    let hooked_text = text_of(&hooked_result);
    assert!(hooked_text.contains("research evidence omitted"), "{hooked_text}");
    assert!(hooked_text.len() < 1_000, "the inflated payload was published: {} bytes", hooked_text.len());
    let snapshot = app.research.turn_snapshot(&hooked.id);
    let charged = snapshot.inline_evidence_bytes + snapshot.published_evidence_bytes;
    assert_eq!(charged, 25, "the direct result and the after-hook growth share the reservation");
    assert!(charged <= 100);

    // ---- 18. A same-session policy change cannot widen a frozen turn ----
    restarted.set_policy(&restart_session.id, ResearchPolicy::default());
    assert!(matches!(
        gate.admit(reissue("call_after_change", "assistant_after_change")).await,
        ResearchCallDecision::Deferred { limit: ResearchLimit::TurnRounds, .. }
    ));
    assert!(restarted.exhausted(&restart_session.id), "a frozen enabled turn stays exhausted after a disable");
    app.sessions
        .prompt(&restart_session.id, rally_core::session::PromptInput { text: "fresh".into(), delivery: Some(rally_schema::event::Delivery::Queue), ..Default::default() })
        .await
        .unwrap();
    rally_core::inbox::promote(&app.bus, &app.sessions.locks, &restart_session.id, rally_core::inbox::Scope::Input).await.unwrap();
    // A new human anchor adopts the new (disabled) policy.
    assert!(matches!(gate.admit(reissue("call_fresh", "assistant_fresh")).await, ResearchCallDecision::Admitted));

    // ---- 19. Removing B mid-turn does not make old evidence unbounded ----
    let frozen_budget = session("frozen-budget").await;
    app.research.set_policy(
        &frozen_budget.id,
        ResearchPolicy {
            enabled: true,
            max_searches_per_round: Some(2),
            max_fetches_per_round: Some(2),
            max_inline_bytes_per_round: Some(100),
            max_rounds_per_turn: Some(5),
            ..ResearchPolicy::default()
        },
    );
    let frozen_gate: Arc<dyn ResearchCallGate> = app.research.clone();
    assert!(matches!(
        frozen_gate
            .admit(ResearchCall { session_id: frozen_budget.id.clone(), message_id: "response_fb".into(), call_id: "fb_1".into(), operation: ResearchOperation::Search })
            .await,
        ResearchCallDecision::Admitted
    ));
    app.research.set_policy(&frozen_budget.id, ResearchPolicy::default());
    assert_eq!(app.research.inline_budget(&frozen_budget.id, "fb_1"), Some(25), "the frozen turn keeps its B");
    let grant = app.research.evidence(EvidenceRequest {
        session_id: frozen_budget.id.clone(),
        call_id: "fb_1".into(),
        operation: ResearchOperation::Search,
        inline_bytes: 10_000,
        source: None,
    });
    assert!(!grant.unbounded, "a removed B must not make old evidence unbounded");
    assert_eq!(grant.granted, 25);

    // ---- 20. A corrupt journal fails closed even when the requested policy is inactive ----
    let corrupt_default = session("corrupt-default").await;
    app.research.set_policy(&corrupt_default.id, ResearchPolicy::default());
    app.db.kv_set(&format!("research:session:{}", corrupt_default.id), &json!("not a journal")).unwrap();
    assert!(matches!(
        app.research
            .admit_actual(ResearchRequest {
                session_id: corrupt_default.id.clone(),
                message_id: "resp_cd".into(),
                call_id: "cd_1".into(),
                operation: ResearchOperation::Search,
                local: false,
            })
            .await,
        ResearchAdmission::Deferred { limit: ResearchLimit::JournalUnavailable, .. }
    ));
    assert!(app.research.exhausted(&corrupt_default.id), "corrupt state is not ignored");
}
