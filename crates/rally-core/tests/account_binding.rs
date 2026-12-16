//! A session's account binding survives a rename (the credential id is the identity), legacy label
//! rows still resolve, `session.account` moves a session to another credential of its integration,
//! and the one-shot migration rewrites what it can and reports what it cannot.
//!
//! The provider is a local mock: the point is which `Authorization` the next turn carries, not what
//! the model answers.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::{body::Body, http::Response, routing::post, Json, Router};
use parking_lot::Mutex;
use serde_json::{json, Value};

use rally_ai::credentials::store::{CreateCredential, CredentialUpdate};
use rally_ai::credentials::CredentialValue;
use rally_core::app::App;
use rally_core::inbox::Scope;
use rally_core::models::{AccountBinding, MigrationReport};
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

/// One turn against the mock provider: the `Authorization` keys it saw, in order.
struct Fixture {
    /// The credential key of every chat request (the title generator's are not counted).
    keys: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    async fn new(tag: &str) -> (Fixture, Arc<App>, Arc<rally_core::runner::Engine>, String) {
        let root = std::env::temp_dir().join(format!("rally-account-binding-{tag}-{}", std::process::id()));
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

        let keys = Arc::new(Mutex::new(Vec::new()));
        let k = keys.clone();
        let mock = Router::new().route(
            "/v1/chat/completions",
            post(move |headers: axum::http::HeaderMap, body: Json<Value>| {
                let k = k.clone();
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
                    k.lock().push(key);
                    text("answered")
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });

        std::fs::write(project.join("extra.txt"), "local fixture").unwrap();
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

        let global = Global::acquire().unwrap();
        let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
        let app = App::new(global, db, "2.3.1");
        let services = rally_tools::tools::Services {
            formatter: Arc::new(rally_tools::formatter::Formatter::new()),
            ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), reqwest::Client::new())),
            shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
            websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), reqwest::Client::new())),
            http: reqwest::Client::new(),
        };
        let engine = rally_core::runner::Engine::new(app.clone(), &services);
        engine.install();
        (Fixture { keys }, app, engine, project.display().to_string())
    }
}

async fn turn(fixture: &Fixture, app: &App, session: &str) {
    let before = fixture.keys.lock().len();
    app.sessions.prompt(session, PromptInput { text: format!("turn {}", before), ..Default::default() }).await.unwrap();
    app.coordinator().wake(session, Scope::Input);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        if app.sessions.get(session).map(|s| s.outcome.is_some()).unwrap_or(true) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "session {session} never settled");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while fixture.keys.lock().len() == before {
        assert!(tokio::time::Instant::now() < deadline, "the turn never reached the provider");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bound_account_survives_its_rename_legacy_labels_resolve_and_the_migration_rewrites_what_it_can() {
    let (fixture, app, engine, directory) = Fixture::new("rename").await;
    let store = engine.models.integrations_for(None).store().clone();
    let mut so = CreateCredential::new("hms", CredentialValue::key("key-so"));
    so.label = Some("OpenAI So".into());
    so.activate = Some(false);
    let so = store.create(so).await.unwrap();
    let mut kh = CreateCredential::new("hms", CredentialValue::key("key-kh"));
    kh.label = Some("OpenAI KH".into());
    kh.activate = Some(true);
    let kh = store.create(kh).await.unwrap();

    let location = LocationRef { directory, workspace_id: None };
    let session = app.sessions.create(CreateInput { location: Some(location.clone()), title: Some("bound".into()), ..Default::default() }).await.unwrap();
    engine.models.bind_account_id(&session.id, "hms", &so.id, "OpenAI So").unwrap();

    // The id is the identity: the row is written in the `{id,label}` form.
    assert_eq!(
        engine.models.account_binding_entry(&session.id, "hms"),
        Some(AccountBinding { id: Some(so.id.clone()), label: Some("OpenAI So".into()) })
    );
    turn(&fixture, &app, &session.id).await;
    assert_eq!(fixture.keys.lock().last().map(String::as_str), Some("key-so"), "the bound account served the turn");

    // Renaming the account must not orphan the session: the binding still names the same id.
    store.update(&so.id, CredentialUpdate { label: Some("OpenAI So (renamed)".into()), value: None }).await.unwrap();
    turn(&fixture, &app, &session.id).await;
    assert_eq!(fixture.keys.lock().last().map(String::as_str), Some("key-so"), "the renamed account still serves the session");
    let account = engine.models.account_binding_entry(&session.id, "hms").unwrap();
    assert_eq!(account.id.as_deref(), Some(so.id.as_str()));

    // Repository-wide, a database may still hold a label binding from a build that predates ids;
    // migrate those first so this test's counts are its own.
    engine.models.migrate_account_bindings().await.unwrap();
    // A label row from an older build (the bare string) still resolves, by name.
    let legacy = app.sessions.create(CreateInput { location: Some(location.clone()), title: Some("legacy".into()), ..Default::default() }).await.unwrap();
    let key = format!("credential-binding:{}", json!([legacy.id, "hms"]));
    app.db.kv_set(&key, &Value::String("OpenAI KH".into())).unwrap();
    turn(&fixture, &app, &legacy.id).await;
    assert_eq!(fixture.keys.lock().last().map(String::as_str), Some("key-kh"), "a legacy label binding resolves");

    // Order: the id wins over a label that would name another row.
    let both = app.sessions.create(CreateInput { location: Some(location.clone()), title: Some("both".into()), ..Default::default() }).await.unwrap();
    engine.models.bind_account_id(&both.id, "hms", &kh.id, "OpenAI So (renamed)").unwrap();
    turn(&fixture, &app, &both.id).await;
    assert_eq!(fixture.keys.lock().last().map(String::as_str), Some("key-kh"), "the credential id wins over the stored label");

    // `session.account`: another credential of the same integration is accepted and the next turn uses it.
    engine.session_account_switch(&session.id, &kh.id).await.unwrap();
    assert_eq!(
        engine.models.account_binding_entry(&session.id, "hms"),
        Some(AccountBinding { id: Some(kh.id.clone()), label: Some("OpenAI KH".into()) })
    );
    turn(&fixture, &app, &session.id).await;
    assert_eq!(fixture.keys.lock().last().map(String::as_str), Some("key-kh"), "the switched account serves the next turn");
    // A credential from another integration is refused, and the binding is untouched.
    let mut other = CreateCredential::new("other", CredentialValue::key("key-other"));
    other.label = Some("Other Key".into());
    let other = store.create(other).await.unwrap();
    let e = engine.session_account_switch(&session.id, &other.id).await.unwrap_err();
    assert!(e.to_string().contains(&format!("does not belong to hms")), "cross-integration credential rejected: {e}");
    assert_eq!(engine.models.account_binding_entry(&session.id, "hms").unwrap().id.as_deref(), Some(kh.id.as_str()));

    // Projection: the live label, never the stored one, once the binding resolves.
    let info = engine.session_info(&session.id).await.unwrap().expect("session row");
    let account = info.account.expect("a bound session reports its account");
    assert_eq!(account.integration, "hms");
    assert_eq!(account.label, "OpenAI KH");
    assert_eq!(account.credential_id.as_deref(), Some(kh.id.as_str()));
    assert!(!account.missing, "a live binding is not missing");
    // An unbound session reports none.
    let fresh = app.sessions.create(CreateInput { location: Some(location.clone()), title: Some("fresh".into()), ..Default::default() }).await.unwrap();
    assert!(engine.session_info(&fresh.id).await.unwrap().unwrap().account.is_none());

    // Migration: a plain-label row whose account exists is rewritten to `{id,label}`; one whose
    // label is gone (an account deleted or relabelled before ids were stored) is left alone.
    // The migration ran once before the legacy row was written (one-shot), so its marker is dropped
    // here: this asserts what that one run does on a database that still holds pre-id rows.
    let plain = app.sessions.create(CreateInput { location: Some(location.clone()), title: Some("plain".into()), ..Default::default() }).await.unwrap();
    app.db.kv_remove("credential-binding-migration:v1").unwrap();
    // The earlier run rewrote the legacy row above; rewrite it back so the count below is exact.
    let legacy_key = format!("credential-binding:{}", json!([legacy.id, "hms"]));
    app.db.kv_set(&legacy_key, &Value::String("OpenAI KH".into())).unwrap();
    let key = format!("credential-binding:{}", json!([plain.id, "hms"]));
    app.db.kv_set(&key, &Value::String("OpenAI KH".into())).unwrap();
    assert_eq!(
        engine.models.account_binding_entry(&plain.id, "hms"),
        Some(AccountBinding { id: None, label: Some("OpenAI KH".into()) }),
        "a label alone is stored until the migration"
    );
    let orphan_key = format!("credential-binding:{}", json!(["ses_orphan", "hms"]));
    app.db.kv_set(&orphan_key, &Value::String("OpenAI".into())).unwrap();
    // The marker is absent on a fresh database, so the migration runs now.
    let report: MigrationReport = engine.models.migrate_account_bindings().await.unwrap();
    assert_eq!(report.rewritten, 2, "both resolvable label rows are rewritten: {report:?}");
    assert_eq!(report.orphaned, vec!["hms: OpenAI".to_string()]);
    let rewritten = engine.models.account_binding_entry(&plain.id, "hms").unwrap();
    assert_eq!(rewritten.id.as_deref(), Some(kh.id.as_str()));
    assert_eq!(rewritten.label.as_deref(), Some("OpenAI KH"));
    assert_eq!(app.db.kv_get(&orphan_key).unwrap(), Some(Value::String("OpenAI".into())), "the orphan is reported, not deleted");
    // One-shot: a second run finds the marker and does nothing.
    assert_eq!(engine.models.migrate_account_bindings().await.unwrap(), MigrationReport::default());

    // A stale binding leaves the stored label and no id rather than vanishing, and is marked missing.
    engine.models.bind_account_id("ses_stale", "hms", "cred_gone", "OpenAI Gone").unwrap();
    let stale = engine.models.account_projection("ses_stale", "hms").await.expect("a stale binding is reported");
    assert_eq!(stale.integration, "hms");
    assert_eq!(stale.label, "OpenAI Gone", "the stored label is kept");
    assert!(stale.missing, "the binding resolves to no live credential");
    assert_eq!(stale.credential_id, None);

}

struct NoStore;

#[async_trait]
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
