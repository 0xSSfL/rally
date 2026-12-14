//! HO-04 wiring: a declared `instructions.budget` changes the instruction baseline every request
//! carries, and no declared budget leaves it exactly as before. The budget mechanics themselves
//! are unit-tested in `instructions.rs`; this test proves the runner reads the config.

use std::sync::Arc;

use rally_core::app::App;
use rally_core::runner::Engine;
use rally_core::session::CreateInput;
use rally_schema::types::LocationRef;
use serde_json::json;

struct NoStore;
#[async_trait::async_trait]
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

fn provider_config(extra: serde_json::Value) -> serde_json::Value {
    let mut config = json!({
        "model": "mock/m1",
        "providers": {"mock": {
            "name": "Mock",
            "package": "@opencode/ai/providers/openai-compatible",
            "settings": {"baseURL": "http://127.0.0.1:1/v1", "apiKey": "test"},
            "models": {"m1": {"name": "Mock One", "limit": {"context": 100000, "output": 4096}}}
        }}
    });
    for (key, value) in extra.as_object().unwrap() {
        config[key] = value.clone();
    }
    config
}

/// The instruction baseline a request carries for a session in `dir`.
async fn baseline(app: &Arc<App>, engine: &Arc<Engine>, dir: &std::path::Path) -> String {
    let session = app
        .sessions
        .create(CreateInput { location: Some(LocationRef { directory: dir.display().to_string(), workspace_id: None }), ..Default::default() })
        .await
        .unwrap();
    let selected = engine.select(&session.id).await.unwrap();
    rally_core::instruction_state::prepare(&app.bus, &selected.sources, &session.id).unwrap();
    engine.load(selected).await.unwrap().initial
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declared_budget_changes_the_baseline_and_an_undeclared_one_does_not() {
    let root = std::env::temp_dir().join(format!("rally-instruction-budget-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (key, value) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        unsafe { std::env::set_var(key, root.join(value)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_TEST_HOME", root.join("home"));
    }
    // One line repeated, well past the declared budget below.
    let agents = "Always run the tests before committing.\n".repeat(200);
    let plain = root.join("plain");
    let budgeted = root.join("budgeted");
    for (dir, extra) in [
        (&plain, json!({})),
        (&budgeted, json!({"instructions": {"budget": {"agents_md": {"limit": 500}}}})),
    ] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("AGENTS.md"), &agents).unwrap();
        std::fs::write(dir.join("rally.json"), provider_config(extra).to_string()).unwrap();
    }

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

    let unbudgeted = baseline(&app, &engine, &plain).await;
    let budgeted = baseline(&app, &engine, &budgeted).await;
    // Undeclared: the whole file is sent, with no marker.
    assert!(unbudgeted.contains("Always run the tests before committing."), "{unbudgeted}");
    assert!(!unbudgeted.contains("instructions.budget"), "{unbudgeted}");
    // Declared: the source is bounded and the marker names it and the omitted size.
    assert!(budgeted.contains("instructions.budget.agents_md"), "{budgeted}");
    assert!(budgeted.contains("chars omitted") || budgeted.contains("chars;"), "{budgeted}");
    assert!(budgeted.len() < unbudgeted.len(), "{} !< {}", budgeted.len(), unbudgeted.len());
}
