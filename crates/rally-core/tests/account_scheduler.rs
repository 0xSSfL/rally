//! The account scheduler end to end: with `router.enabled: false` and `router.account_scheduler: true`,
//! a turn that 429s on one credential of an integration must move to another credential of the *same*
//! model — not to another model, and not fail. The move itself must happen; it is deliberately not
//! narrated in the transcript (see the note at the end of the test).
//!
//! The quota source is injected, so the test never touches the network for a quota reading. The HTTP
//! shape of the real probe (`GET {baseURL}/models`, `User-Agent: rally/<version>`) is covered by the unit
//! test in `rally_core::scheduler`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use axum::{body::Body, http::Response, routing::post, Json, Router};
use parking_lot::Mutex;
use serde_json::{json, Value};

use rally_ai::credentials::store::CreateCredential;
use rally_ai::credentials::CredentialValue;
use rally_core::app::App;
use rally_core::health;
use rally_core::inbox::Scope;
use rally_core::scheduler::{CredentialQuota, CredentialQuotaSource, QuotaProbe};
use rally_core::session::{CreateInput, PromptInput};
use rally_schema::types::LocationRef;
use rally_util::Global;

fn text(t: &str) -> Response<Body> {
    let mut body = String::new();
    for chunk in [
        json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","content":t}}]}),
        json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":5,"total_tokens":15}}),
    ] {
        body.push_str(&format!("data: {chunk}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    Response::builder().header("content-type", "text/event-stream").body(Body::from(body)).unwrap()
}

#[derive(Default)]
struct Hits {
    /// The credential key each chat request carried, in order.
    keys: Mutex<Vec<String>>,
    total: AtomicUsize,
    fail_first: AtomicBool,
    ambiguous: AtomicBool,
    requests: Mutex<Vec<(String, String)>>,
    requests_changed: tokio::sync::Notify,
    task_sessions: Mutex<HashMap<String, String>>,
    expected_keys: Mutex<HashMap<String, String>>,
    engine: Mutex<Option<std::sync::Weak<rally_core::runner::Engine>>>,
    binding_errors: Mutex<Vec<String>>,
}

impl Hits {
    fn task(&self, tag: impl Into<String>, session: &str) -> String {
        let tag = tag.into();
        assert!(self.task_sessions.lock().insert(tag.clone(), session.to_string()).is_none(), "unique task tag");
        tag
    }

    /// Check at HTTP receipt, before a failure can move this session to its next assignment.
    /// Record failures for the test task, rather than panicking inside an axum request task.
    fn check_binding(&self, prompt: &str, actual_key: &str) {
        let matches = self.task_sessions.lock().iter()
            .filter(|(tag, _)| prompt.contains(&format!("\"{tag}\"")))
            .map(|(tag, session)| (tag.clone(), session.clone())).collect::<Vec<_>>();
        if matches.len() != 1 {
            self.binding_errors.lock().push("request must identify exactly one registered session task".into());
            return;
        }
        let (tag, session) = &matches[0];
        let engine = self.engine.lock().as_ref().and_then(std::sync::Weak::upgrade).expect("fixture engine");
        // This getter reads rally's persisted KV record, not the router's in-memory account.
        let Some(label) = engine.models.account_binding(session, "hms") else {
            self.binding_errors.lock().push(format!("{tag}: session has no persisted assignment"));
            return;
        };
        let expected = self.expected_keys.lock().get(&label).cloned().expect("known fixture label");
        if actual_key != expected {
            self.binding_errors.lock().push(format!("{tag}: Authorization disagrees with session {session}'s persisted {label}"));
        }
    }

    fn assert_bindings(&self) {
        let errors = self.binding_errors.lock();
        assert!(errors.is_empty(), "actual request/session binding errors: {errors:?}");
    }
}

/// A fixed quota source: every credential has plenty of headroom, so the choice is made on health
/// and slots alone — the sticky-then-failover path this test is about.
struct Plenty;

#[async_trait]
impl CredentialQuotaSource for Plenty {
    async fn probe(&self, _probe: &QuotaProbe) -> Option<CredentialQuota> {
        Some(CredentialQuota { remaining: 480_000_000.0, limit: Some(500_000_000.0), resets_at: None, source: "test".into() })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_429_on_one_key_moves_the_turn_to_another_key_of_the_same_model() {
    let root = std::env::temp_dir().join(format!("rally-account-scheduler-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(k, root.join(v)) };
    }
    unsafe {
        std::env::set_var("OPENCODE_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("OPENCODE_TEST_HOME", root.join("home"));
    }

    let hits = Arc::new(Hits::default());
    let h = hits.clone();
    let fixture = project.join("fixture.txt");
    std::fs::write(&fixture, "local fixture").unwrap();
    let mock = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: axum::http::HeaderMap, body: Json<Value>| {
            let h = h.clone();
            let fixture = fixture.clone();
            async move {
                // The title generator asks a different question; answer it without counting.
                if body.0.to_string().contains("You name conversations") {
                    return text("Title");
                }
                let key = headers
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .trim_start_matches("Bearer ")
                    .to_string();
                h.keys.lock().push(key.clone());
                // Child completion notices also arrive as user-role wire messages. Attribute the
                // HTTP request to the latest tagged task, not a later harness notification.
                let prompt = body.0["messages"].as_array().into_iter().flatten().rev()
                    .find(|m| m["role"] == "user" && m["content"].to_string().contains("pool-"))
                    .map(|m| m["content"].to_string()).unwrap_or_default();
                h.check_binding(&prompt, &key);
                h.requests.lock().push((prompt.clone(), key.clone()));
                h.requests_changed.notify_one();
                h.total.fetch_add(1, Ordering::SeqCst);
                if h.ambiguous.load(Ordering::SeqCst) {
                    return Response::builder().status(429).header("content-type", "application/json")
                        .header("retry-after", "60")
                        .body(Body::from(r#"{"error":{"message":"capacity reached","type":"rate_limit"}}"#)).unwrap();
                }
                if prompt.contains("pool-multistep") && !body.0["messages"].as_array().into_iter().flatten().any(|m| m["role"] == "tool") {
                    let args = json!({"path": fixture.display().to_string()}).to_string();
                    let call = json!({"id":"c","choices":[{"index":0,"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"read-fixture","type":"function","function":{"name":"read","arguments":args}}]}}]});
                    let finish = json!({"id":"c","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
                    return Response::builder().header("content-type", "text/event-stream")
                        .body(Body::from(format!("data: {call}\n\ndata: {finish}\n\ndata: [DONE]\n\n"))).unwrap();
                }
                if key == "key-1" && h.fail_first.load(Ordering::SeqCst) {
                    // The first credential is out of quota for the day: a non-retryable provider
                    // failure, which is the `StepError::Failed` path the router exists for.
                    Response::builder()
                        .status(429)
                        .header("content-type", "application/json")
                        .header("retry-after", "3600")
                        .body(Body::from(r#"{"error":{"message":"daily quota reached","type":"quota"}}"#))
                        .unwrap()
                } else {
                    text("answered by the second key")
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

    std::fs::write(
        project.join("rally.json"),
        json!({
            "model": "hms/m1",
            "providers": {"hms": {
                "name": "Mock",
                "package": "@opencode/ai/providers/openai-compatible",
                "settings": {"baseURL": format!("http://127.0.0.1:{port}/v1")},
                "models": {"m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}}}
            }}
        })
        .to_string(),
    )
    .unwrap();
    // Failover is OFF and only the account scheduler is on: the key move must not depend on it.
    std::fs::create_dir_all(root.join("config/rally")).unwrap();
    std::fs::write(
        root.join("config/rally/cli.json"),
        json!({"router": {"enabled": false, "account_scheduler": true}}).to_string(),
    )
    .unwrap();

    let global = Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.3.1");
    // No network for the quota probe: the scheduler's source is injected.
    app.scheduler.set_source(Arc::new(Plenty));
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
        http: reqwest::Client::new(),
    };
    let engine = rally_core::runner::Engine::new(app.clone(), &services);
    engine.install();
    *hits.engine.lock() = Some(Arc::downgrade(&engine));

    // A realistic pool. The interactive default deliberately points at Key 35: it must not seed
    // every new session, and scheduling must never mutate that default to bind a request.
    let store = engine.models.integrations_for(None).store().clone();
    for n in 1..=46 {
        let label = format!("Key {n:02}");
        let key = format!("key-{n}");
        hits.expected_keys.lock().insert(label.clone(), key.clone());
        let mut input = CreateCredential::new("hms", CredentialValue::key(key));
        input.label = Some(label.into());
        input.activate = Some(n == 35);
        store.create(input).await.unwrap();
    }

    let location = LocationRef { directory: project.display().to_string(), workspace_id: None };
    let mut sessions = Vec::new();
    for n in 0..46 {
        let session = app.sessions.create(CreateInput {
            location: Some(location.clone()),
            parent_id: if n % 2 == 1 { sessions.first().cloned() } else { None },
            title: Some(format!("pool {n}")), ..Default::default()
        }).await.unwrap();
        app.sessions.prompt(&session.id, PromptInput { text: hits.task(format!("pool-initial-{n}"), &session.id), ..Default::default() }).await.unwrap();
        app.coordinator().wake(&session.id, Scope::Input);
        await_settled(&app, &session.id).await;
        sessions.push(session.id);
    }
    let initial = hits.requests.lock().clone();
    let keys: std::collections::HashSet<_> = initial.iter()
        .filter(|(p, _)| p.contains("pool-initial-")).map(|(_, key)| key.clone()).collect();
    assert_eq!(keys.len(), 46, "fresh roots and children use all keys, not the global active label");
    hits.assert_bindings();
    // Bound engine fan-out on small development machines; these requests still overlap and carry
    // different credentials, while the separate atomic-assignment test covers a 46-way pool.
    for (group, chunk) in sessions.chunks(4).enumerate() {
        for (offset, session) in chunk.iter().enumerate() {
            app.sessions.prompt(session, PromptInput {
                text: hits.task(format!("pool-repeat-{}", group * 4 + offset), session), ..Default::default()
            }).await.unwrap();
            app.coordinator().wake(session, Scope::Input);
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
        while (group * 4..group * 4 + chunk.len()).any(|n| {
            !hits.requests.lock().iter().any(|(p, _)| p.contains(&format!("pool-repeat-{n}\"")))
        }) {
            assert!(tokio::time::Instant::now() < deadline, "repeat turns never reached provider");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        for session in chunk { await_settled(&app, session).await; }
    }
    let repeated = hits.requests.lock().clone();
    for n in 0..46 {
        let first = initial.iter().find(|(p, _)| p.contains(&format!("pool-initial-{n}\""))).expect("first request");
        let next = repeated.iter().find(|(p, _)| p.contains(&format!("pool-repeat-{n}\""))).expect("next request");
        assert_eq!(first.1, next.1, "session {n} keeps its actual Authorization across turns");
    }
    hits.assert_bindings();
    // Existing clustered assignments must move when their shared key is blocked, even with model
    // failover disabled. Token quota is still plentiful: this is capacity, not quota exhaustion.
    let pool = app.scheduler.pool();
    pool.cool_down(rally_core::scheduler::SlotKey::new("hms", "Key 35"), std::time::Duration::from_secs(3600));
    for (n, session) in sessions.iter().take(4).enumerate() {
        engine.models.bind_account(session, "hms", "Key 35").unwrap();
        app.sessions.prompt(session, PromptInput { text: hits.task(format!("pool-cluster-{n}"), session), ..Default::default() }).await.unwrap();
        app.coordinator().wake(session, Scope::Input);
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    while (0..4).any(|n| {
        !hits.requests.lock().iter().any(|(p, _)| p.contains(&format!("pool-cluster-{n}\"")))
    }) {
        assert!(tokio::time::Instant::now() < deadline, "clustered sessions never recovered");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for session in sessions.iter().take(4) { await_settled(&app, session).await; }
    let clustered = hits.requests.lock().iter().filter(|(p, _)| p.contains("pool-cluster-"))
        .map(|(_, key)| key.clone()).collect::<Vec<_>>();
    assert!(clustered.len() >= 4); // child completion notices can legitimately wake the parent again
    assert!(clustered.iter().all(|key| key != "key-35"), "blocked key was not retried");
    assert!(clustered.iter().collect::<std::collections::HashSet<_>>().len() > 1, "cluster redistributed");
    hits.assert_bindings();
    let multistep = app.sessions.create(CreateInput {
        location: Some(location.clone()), title: Some("multistep".into()), ..Default::default()
    }).await.unwrap();
    app.sessions.prompt(&multistep.id, PromptInput { text: hits.task("pool-multistep", &multistep.id), ..Default::default() }).await.unwrap();
    app.coordinator().wake(&multistep.id, Scope::Input);
    await_settled(&app, &multistep.id).await;
    let requests = hits.requests.lock().clone();
    let step_keys = requests.iter().filter(|(prompt, _)| prompt.contains("pool-multistep")).map(|(_, key)| key).collect::<Vec<_>>();
    assert_eq!(step_keys.len(), 2, "exactly two requests: switching credentials adds none");
    assert_eq!(step_keys[0], step_keys[1], "tool continuation keeps the session credential");
    hits.assert_bindings();
    // When all keys are full, a new session queues before sending anything. Cancellation must
    // return promptly without a provider request or a leaked semaphore permit.
    let mut held = Vec::new();
    for n in 1..=46 {
        if n == 35 { continue; } // already blocked by its Retry-After
        let key = rally_core::scheduler::SlotKey::new("hms", format!("Key {n:02}"));
        pool.configure(&key, rally_core::scheduler::AccountLimits {
            concurrency: Some(1.try_into().unwrap()), rpm: None,
        });
        held.push(pool.acquire_blocking(&key).await);
    }
    let queued = app.sessions.create(CreateInput {
        location: Some(location.clone()), title: Some("queued".into()), ..Default::default()
    }).await.unwrap();
    app.sessions.prompt(&queued.id, PromptInput { text: hits.task("pool-queued", &queued.id), ..Default::default() }).await.unwrap();
    let cancel = tokio_util::sync::CancellationToken::new();
    let drain = engine.drain(&queued.id, false, Scope::Input, cancel.clone());
    tokio::pin!(drain);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(200), drain.as_mut()).await.is_err());
    cancel.cancel();
    assert!(tokio::time::timeout(std::time::Duration::from_secs(3), drain).await.unwrap().is_err());
    assert!(!hits.requests.lock().iter().any(|(prompt, _)| prompt.contains("pool-queued")));
    drop(held);
    hits.keys.lock().clear();
    hits.total.store(0, Ordering::SeqCst);
    hits.fail_first.store(true, Ordering::SeqCst);
    let session = app
        .sessions
        .create(CreateInput { location: Some(location), title: Some("scheduler".into()), ..Default::default() })
        .await
        .unwrap();
    engine.models.bind_account(&session.id, "hms", "Key 01").unwrap();
    app.sessions.prompt(&session.id, PromptInput { text: hits.task("pool-failover", &session.id), ..Default::default() }).await.unwrap();
    app.coordinator().wake(&session.id, Scope::Input);

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    while hits.total.load(Ordering::SeqCst) < 2 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    await_settled(&app, &session.id).await;

    let keys = hits.keys.lock().clone();
    assert_eq!(keys.first().map(String::as_str), Some("key-1"), "the selected key served first: {keys:?}");
    assert!(
        keys.iter().any(|k| k != "key-1"),
        "the turn moved to the integration's other credential instead of failing: {keys:?}"
    );
    let outcome = app.sessions.get(&session.id).map(|s| s.outcome.clone());
    assert!(
        matches!(outcome, Ok(Some(rally_schema::types::Outcome::Succeeded))),
        "the turn completed on the second key: {outcome:?}"
    );
    hits.assert_bindings();

    // Binding a session cannot race with another request by changing the global selection.
    let rows = store.all().await.unwrap();
    let active = rows.iter().find(|c| c.active == Some(true)).map(|c| c.label.clone());
    assert_eq!(active.as_deref(), Some("Key 35"), "the interactive default is unchanged");

    // The failure is charged to the key that failed, on this model — not to the integration.
    let registry = health::Health::load(&app.global);
    let failed = health::Key::new("hms".to_string(), Some("Key 01".into()), "m1".to_string());
    assert!(registry.get(&failed).is_some(), "Key 01's failure was recorded: {:?}", registry.records().collect::<Vec<_>>());
    let healthy = health::Key::new("hms".to_string(), Some("Key 02".into()), "m1".to_string());
    assert!(
        registry.get(&healthy).is_none_or(|r| r.state == health::State::Ok),
        "the key that answered was not marked broken: {:?}",
        registry.get(&healthy)
    );

    // The switch is deliberately silent in the transcript: with ~35 rotating credentials a move
    // happens on nearly every turn, and one synthetic row per move buried the conversation. The
    // mechanism is still proven by the assertions above — the active key moved and the failure was
    // charged to the key that failed. What must not exist any more is the narration.
    let notices: Vec<(Option<String>, String, Value)> = app
        .db
        .session_messages(&session.id)
        .unwrap()
        .into_iter()
        .filter_map(|(_, m)| match m {
            rally_schema::Message::Synthetic { description, text, metadata, .. } => {
                Some((description, text, json!(metadata)))
            }
            _ => None,
        })
        .collect();
    assert!(
        notices.iter().all(|(description, _, _)| description.as_deref() != Some("account scheduler")),
        "the account move is no longer announced in the transcript: {notices:?}"
    );
    assert!(
        notices.iter().all(|(description, _, _)| description.as_deref() != Some("provider router")),
        "no model failover happened, and a switch is not narrated either: {notices:?}"
    );

    // Unknown scope gets one failover, not a sweep through 46 keys. The second generic 429 parks
    // the integration for Retry-After; cancelling that wait must not issue any further requests.
    hits.ambiguous.store(true, Ordering::SeqCst);
    let ambiguous = app.sessions.create(CreateInput {
        location: Some(LocationRef { directory: project.display().to_string(), workspace_id: None }),
        title: Some("ambiguous limit".into()), ..Default::default()
    }).await.unwrap();
    app.sessions.prompt(&ambiguous.id, PromptInput { text: hits.task("pool-ambiguous", &ambiguous.id), ..Default::default() }).await.unwrap();
    // Snapshot genuinely available keys before either unknown 429. Afterward, choose a third key
    // that neither request used: its admission cannot close because of either key's own cooldown.
    let untouched_candidates = hits.expected_keys.lock().iter().filter_map(|(label, key)| {
        let slot = rally_core::scheduler::SlotKey::new("hms", label);
        (pool.has_free(&slot) && pool.in_flight(&slot) == 0).then(|| (slot, key.clone()))
    }).collect::<Vec<_>>();
    assert!(untouched_candidates.len() >= 3, "unknown-limit scenario starts with independent free capacity");
    let cancel = tokio_util::sync::CancellationToken::new();
    let drain = engine.drain(&ambiguous.id, false, Scope::Input, cancel.clone());
    tokio::pin!(drain);
    let untouched = tokio::select! {
        result = &mut drain => panic!("unknown rate-limit drain ended before admission wait: {result:?}"),
        observed = tokio::time::timeout(std::time::Duration::from_secs(120), async {
            loop {
                let notified = hits.requests_changed.notified();
                if hits.requests.lock().iter().filter(|(p, _)| p.contains("pool-ambiguous")).count() >= 2 {
                    break;
                }
                notified.await;
            }
            let keys = hits.requests.lock().iter().filter(|(p, _)| p.contains("pool-ambiguous"))
                .map(|(_, key)| key.clone()).collect::<Vec<_>>();
            assert_eq!(keys.len(), 2, "do not sweep keys while establishing shared backoff");
            assert_ne!(keys[0], keys[1], "the first unknown limit gets an alternate key");
            let (untouched, _) = untouched_candidates.iter().find(|(_, key)| !keys.contains(key))
                .expect("a previously available third key").clone();
            loop {
                assert_eq!(hits.requests.lock().iter().filter(|(p, _)| p.contains("pool-ambiguous")).count(), 2,
                    "no third request while establishing integration backoff");
                assert_eq!(pool.in_flight(&untouched), 0, "third key was not consumed by another request");
                if !pool.has_free(&untouched) {
                    break untouched;
                }
                // Let the runner process response two. Wait for a state transition, not an
                // arbitrary delay that could cancel before the second 429 was even classified.
                tokio::task::yield_now().await;
            }
        }) => observed.expect("integration backoff was not established on an untouched key"),
    };
    assert!(!pool.has_free(&untouched), "shared backoff is observable before cancellation");
    cancel.cancel();
    assert!(tokio::time::timeout(std::time::Duration::from_secs(3), drain).await.unwrap().is_err());
    let ambiguous_keys = hits.requests.lock().iter().filter(|(p, _)| p.contains("pool-ambiguous"))
        .map(|(_, key)| key.clone()).collect::<Vec<_>>();
    assert_eq!(ambiguous_keys.len(), 2, "no credential sweep on provider-wide capacity");
    assert_ne!(ambiguous_keys[0], ambiguous_keys[1]);
    assert!(!pool.has_free(&untouched), "cancellation does not erase Retry-After");
    hits.assert_bindings();

    std::fs::remove_dir_all(&root).ok();
}

/// Wait until a session has an outcome, i.e. its drain returned.
async fn await_settled(app: &App, session_id: &str) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        if app.sessions.get(session_id).map(|s| s.outcome.is_some()).unwrap_or(true) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "session {session_id} never settled");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

struct NoStore;

#[async_trait::async_trait]
impl rally_tools::websearch::WebSearchStore for NoStore {
    async fn kv_get(&self, _: &str) -> Option<Value> {
        None
    }
    async fn kv_set(&self, _: &str, _: Value) {}
    async fn kv_remove(&self, _: &str) {}
    async fn api_key(&self, _: &str) -> Option<String> {
        None
    }
}
