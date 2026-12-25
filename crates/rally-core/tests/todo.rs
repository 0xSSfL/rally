//! The todo list (`tool-todo.test.ts`): the `opencode.tool.todo` plugin adds `todowrite` to a
//! location's native tools by default (`features.todo`; legacy `experimental.todo` still read),
//! drops it on an explicit opt-out, and stays listed either way.

use std::sync::Arc;

use rally_core::{app::App, runner::Engine};

#[tokio::test]
async fn todowrite_is_present_by_default_and_absent_only_on_opt_out() {
    let root = tempfile::tempdir().unwrap();
    for (k, v) in [("XDG_DATA_HOME", "data"), ("XDG_CONFIG_HOME", "config"), ("XDG_STATE_HOME", "state"), ("XDG_CACHE_HOME", "cache")] {
        // SAFETY: this test binary has a single test.
        unsafe { std::env::set_var(k, root.path().join(v)) };
    }
    unsafe {
        std::env::set_var("RALLY_DISABLE_MODELS_FETCH", "1");
        std::env::set_var("RALLY_DISABLE_FILEWATCHER", "1");
        std::env::set_var("RALLY_TEST_HOME", root.path().join("home"));
    }
    let global = rally_util::Global::acquire().unwrap();
    let db = rally_storage::Database::open(&global.database("latest"), &global.data).unwrap();
    let app = App::new(global, db, "2.1.4");
    let http = reqwest::Client::new();
    let services = rally_tools::tools::Services {
        formatter: Arc::new(rally_tools::formatter::Formatter::new()),
        ripgrep: Arc::new(rally_tools::ripgrep::Ripgrep::new(app.global.bin.clone(), http.clone())),
        shell: rally_tools::shell::service::ShellService::new(app.global.data.clone(), None),
        websearch: Arc::new(rally_tools::websearch::WebSearch::new(Arc::new(NoStore), http.clone())),
        http,
    };
    let engine = Engine::new(app.clone(), &services);

    for (name, config, expected) in [
        ("unset", serde_json::json!({}), true),
        ("off", serde_json::json!({ "features": { "todo": false } }), false),
        ("legacy-off", serde_json::json!({ "experimental": { "todo": false } }), false),
        ("other", serde_json::json!({ "features": { "subagent_depth": 2 } }), true),
        ("on", serde_json::json!({ "features": { "todo": true } }), true),
        // `features` wins over the legacy alias.
        ("features-wins", serde_json::json!({ "features": { "todo": true }, "experimental": { "todo": false } }), true),
    ] {
        let project = root.path().join(name);
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("rally.json"), config.to_string()).unwrap();
        let location = engine.location(&project.display().to_string()).await.unwrap();
        let mcp = engine.mcp(&location).await;
        let registry = engine.base_registry(&location, &mcp).await;
        let names: Vec<String> = registry.list().into_iter().map(|(id, _)| id).collect();
        assert_eq!(names.iter().any(|n| n == "todowrite"), expected, "{name}: {names:?}");
        if expected {
            // Registered after the `subagent` control tools and before `webfetch`, on the native list.
            // Assert the ordering rather than exact neighbours: the control set grows (Phase D added
            // `claim`/`release`/`claims`), and a fixed neighbour pair turns every addition into a
            // failure here instead of a real regression.
            let at = names.iter().position(|n| n == "todowrite").unwrap();
            let before = &names[..at];
            for control in ["list_agents", "send_message", "interrupt_agent", "wait_agent", "claim", "release", "claims"] {
                assert!(before.iter().any(|n| n == control), "{control} must precede todowrite: {names:?}");
            }
            assert_eq!(names[at + 1].as_str(), "webfetch");
            let snapshot = registry.snapshot(&[]);
            assert!(snapshot.direct_tool("todowrite").is_some() && snapshot.codemode_tool("todowrite").is_none());
        }
    }
    let ids = rally_core::plugins::internal_plugins();
    let at = ids.pre.iter().position(|id| id == "opencode.tool.todo").expect("opencode.tool.todo is a pre plugin");
    assert_eq!((ids.pre[at - 1].as_str(), ids.pre[at + 1].as_str()), ("opencode.tool.subagent", "opencode.tool.webfetch"));
}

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
