//! rally-owned extras outside `assets/openapi.json`: the chat-history import endpoints.
//!
//! Three things must hold for every build, because the TUI reads them:
//!
//! * the routes exist on the built router and answer auth like everything else (`401` without credentials),
//! * with no [`RallyApi`] registered they answer `501` — **never** `404`, because `404`/`501` both mean "that peer's
//!   rally is too old" to the TUI and `404` is otherwise an empty "no such route" for a real path typo,
//! * the registered implementation's data comes back in the camelCase shape the TUI deserialises.

mod common;

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::*;
use rally_server::{ImportSource, ImportSummary, RallyApi, RallyApiRef, ServerOptions};
use serde_json::json;

/// An implementation that answers one source and one summary, recording what it was asked.
struct Fake {
    asked: parking_lot::Mutex<Vec<String>>,
}

#[async_trait]
impl RallyApi for Fake {
    async fn import_sources(&self) -> Result<Vec<ImportSource>, String> {
        self.asked.lock().push("sources".into());
        Ok(vec![
            ImportSource {
                id: "opencode".into(),
                name: "opencode".into(),
                path: "/home/u/.local/share/opencode/opencode.db".into(),
                sessions: 58,
                messages: 14_267,
                available: true,
                reason: None,
            },
            ImportSource {
                id: "claude".into(),
                name: "claude".into(),
                path: "/home/u/.claude/projects".into(),
                sessions: 0,
                messages: 0,
                available: false,
                reason: Some("no transcripts found".into()),
            },
        ])
    }

    async fn import_run(&self, source: &str) -> Result<ImportSummary, String> {
        self.asked.lock().push(source.to_string());
        if source == "nope" {
            return Err("Unknown import source \"nope\"".into());
        }
        Ok(ImportSummary { imported_sessions: 58, skipped_sessions: 0, imported_messages: 14_267, skipped_messages: 0, skipped_events: 3 })
    }
}

/// A harness whose server registered `fake`.
fn harness_with(fake: Arc<Fake>) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let mock = Mock::new();
    let opts = ServerOptions { rally: Some(RallyApiRef(fake)), ..options(Some(PASSWORD), dir.path().to_str().unwrap()) };
    let (router, handle) = rally_server::router(mock.clone(), &opts).unwrap();
    Harness { router, handle, mock, dir }
}

#[tokio::test]
async fn unregistered_import_endpoints_answer_501_not_404() {
    // No `RallyApi`: the route must still exist and say "no importer here" with a typed body. A 404 would be
    // indistinguishable from a path typo and would tell the TUI the wrong thing about a peer.
    let h = harness(Some(PASSWORD));
    for (path, body) in [("/api/rally/import/sources", None), ("/api/rally/import", Some(json!({ "source": "opencode" })))] {
        let method = if body.is_some() { "POST" } else { "GET" };
        let r = h.req(method, path, body).await;
        assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED, "{method} {path}");
        assert_eq!(r.header("content-type"), Some("application/json"), "{path}");
        let v = r.json();
        assert_eq!(v["_tag"], "ServiceUnavailable", "{path}");
        assert!(v["message"].as_str().is_some_and(|m| !m.is_empty()), "{path}: {v}");
    }
}

#[tokio::test]
async fn import_endpoints_require_auth() {
    // `build_router` wraps the whole router, extras included, in the gate middleware: no credentials, no answer.
    let h = harness(Some(PASSWORD));
    for (method, path) in [("GET", "/api/rally/import/sources"), ("POST", "/api/rally/import")] {
        let r = h.send(Request::builder().method(method).uri(path).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
}

#[tokio::test]
async fn a_registered_importer_answers_the_camel_case_wire_shape() {
    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());

    let r = h.get("/api/rally/import/sources").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.json(),
        json!({
            "sources": [
                {
                    "id": "opencode", "name": "opencode",
                    "path": "/home/u/.local/share/opencode/opencode.db",
                    "sessions": 58, "messages": 14267, "available": true
                },
                {
                    "id": "claude", "name": "claude", "path": "/home/u/.claude/projects",
                    "sessions": 0, "messages": 0, "available": false, "reason": "no transcripts found"
                }
            ]
        })
    );

    let r = h.req("POST", "/api/rally/import", Some(json!({ "source": "opencode" }))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.json(),
        json!({
            "importedSessions": 58, "skippedSessions": 0, "importedMessages": 14267,
            "skippedMessages": 0, "skippedEvents": 3
        })
    );
    assert_eq!(fake.asked.lock().as_slice(), ["sources", "opencode"]);
}

#[tokio::test]
async fn an_import_failure_carries_the_implementation_reason() {
    // A source that cannot be imported is not a server defect: the reason ("unknown source", "no sessions") is the
    // useful part, so it is the message instead of a log reference.
    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake);
    let r = h.req("POST", "/api/rally/import", Some(json!({ "source": "nope" }))).await;
    assert_eq!(r.status, StatusCode::INTERNAL_SERVER_ERROR);
    let v = r.json();
    assert_eq!(v["_tag"], "ImportFailed");
    assert!(v["message"].as_str().unwrap().contains("Unknown import source"), "{v}");
}

#[tokio::test]
async fn a_malformed_body_is_400_when_an_importer_exists_and_501_when_it_does_not() {
    // The TUI reads `400` as a genuine failure and `501` as "upgrade that machine", so an unregistered server must
    // never answer `400` — not even for a body it has no reason to look at.
    let h = harness(Some(PASSWORD));
    let r = h.req("POST", "/api/rally/import", Some(json!({ "nope": 1 }))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(r.json()["_tag"], "ServiceUnavailable");

    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());
    let r = h.req("POST", "/api/rally/import", Some(json!({ "nope": 1 }))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["_tag"], "InvalidRequestError");
    assert!(fake.asked.lock().is_empty(), "the implementation is never called");
}

#[tokio::test]
async fn the_extras_do_not_disturb_the_spec_routes() {
    // The extras are mounted beside the generated routes; the fallback must still be the empty 404, and a wrong
    // method on an extra must not answer 405 either (the generated routes answer empty 404 for that).
    let h = harness(Some(PASSWORD));
    let r = h.get("/api/missing").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.body.is_empty());

    let r = h.req("POST", "/api/rally/import/sources", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = h.get("/api/rally/import").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}
