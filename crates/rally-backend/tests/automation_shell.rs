//! HTTP round-trip of a shell automation action: a client sends `{ type: "shell", command }`, and `list`/`get` must
//! return the same action rather than dropping or failing to decode it.

mod common;

use std::sync::Arc;

use common::*;
use serde_json::{Value, json};

struct Api {
    engine: Arc<rally_backend::Engine>,
    router: axum::Router,
    cwd: std::path::PathBuf,
    root: std::path::PathBuf,
    _tmp: tempfile::TempDir,
}

fn write(dir: &std::path::Path, config: Value) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("opencode.json"), config.to_string()).unwrap();
}

fn api() -> Api {
    unsafe { std::env::set_var("OPENCODE_DISABLE_MODELS_FETCH", "1") };
    let tmp = tempfile::tempdir().unwrap();
    let root = rally_util::fs::canonicalize(tmp.path()).unwrap();
    let cwd = root.join("enabled");
    write(&cwd, json!({ "experimental": { "automations": true }, "permission": { "*": "allow" } }));
    let app = rally_core::app::App::new(global(&root.join("g")), rally_storage::Database::memory().unwrap(), "1.2.3");
    let runner = rally_core::runner::Engine::new(app.clone(), &rally_core::services::default_services(&app));
    let engine = rally_backend::Engine::with_runner(runner);
    rally_backend::automations::connect(&engine);
    let opts = rally_server::ServerOptions { cwd: Some(cwd.display().to_string()), version: "1.2.3".into(), ready: true, ..Default::default() };
    let (router, _) = rally_server::router(engine.clone() as Arc<dyn rally_server::Backend>, &opts).unwrap();
    Api { engine, router, cwd, root, _tmp: tmp }
}

impl Api {
    async fn req(&self, method: &str, uri: &str, body: Option<Value>) -> (u16, Value) {
        use tower::ServiceExt;
        let mut b = axum::http::Request::builder().method(method).uri(uri).header("x-opencode-directory", self.cwd.display().to_string());
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                axum::body::Body::from(v.to_string())
            }
            None => axum::body::Body::empty(),
        };
        let res = self.router.clone().oneshot(b.body(body).unwrap()).await.unwrap();
        let status = res.status().as_u16();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn session(&self) -> String {
        let (status, body) = self
            .req("POST", "/api/session", Some(json!({ "location": { "directory": self.cwd } })))
            .await;
        assert_eq!(status, 200, "{body}");
        body["data"]["id"].as_str().unwrap().to_string()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automation_shell_action_round_trips_through_create_list_and_get() {
    let a = api();
    let session = a.session().await;
    let command = "echo automation-api";
    let action = json!({ "type": "shell", "command": command });
    let (status, created) = a
        .req(
            "POST",
            "/api/experimental/automation",
            Some(json!({
                "sessionID": session,
                "name": "shell api",
                "trigger": { "type": "every", "every": "1 hour" },
                "action": action,
            })),
        )
        .await;
    assert_eq!(status, 200, "{created}");
    let info = created["data"].clone();
    assert_eq!(info["action"], action, "{info}");
    let id = info["id"].as_str().unwrap();

    let (status, list) = a.req("GET", &format!("/api/experimental/automation?sessionID={session}"), None).await;
    assert_eq!(status, 200, "{list}");
    let rows = list["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{list}");
    assert_eq!(rows[0]["action"], action, "{list}");

    let (status, got) = a.req("GET", &format!("/api/experimental/automation/{id}"), None).await;
    assert_eq!(status, 200, "{got}");
    assert_eq!(got["data"]["action"], action, "{got}");
}
