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
use rally_server::rally_api::{FactoryClaimRow, FactorySnapshot, FactoryTaskRow};
use rally_server::{
    ApiError, ImportSource, ImportSummary, ProjectCreateMode, ProjectCreateOutcome, ProjectCreateRequest,
    ProjectDeleteOutcome, ProjectDeleteRequest,
    ProviderHealth, ProviderHealthActionOutcome, ProviderHealthActionRequest, ProviderHealthRow, RallyApi,
    RallyApiRef, ServerOptions, UsageCacheRow, UsageRecordRow, UsageTokensRow,
};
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

    async fn usage_records(&self, from: Option<i64>, to: i64) -> Result<Vec<UsageRecordRow>, String> {
        self.asked.lock().push(format!("usage:{from:?}:{to}"));
        Ok(vec![UsageRecordRow {
            provider_id: "opencode".into(),
            model_id: "gpt-5.6-sol".into(),
            session_id: "ses_1".into(),
            time_created: 1_790_000_000_000,
            tokens: UsageTokensRow {
                input: 1_000,
                output: 200,
                reasoning: 30,
                cache: UsageCacheRow { read: 400, write: 50 },
            },
            cost: 0.25,
            credential_label: None,
        }])
    }

    async fn provider_health(&self) -> Result<ProviderHealth, ApiError> {
        self.asked.lock().push("provider-health".into());
        Ok(ProviderHealth {
            generated_at: 1_700_000_000_000.0,
            records: vec![ProviderHealthRow {
                provider_id: "opencode".into(),
                account: None,
                model_id: "deepseek".into(),
                state: "quota_exhausted".into(),
                available: false,
                retry_at: Some(1_700_003_600_000.0),
                remaining_ms: Some(3_600_000.0),
                failures: 1,
                last_ok: None,
                last_error: Some(1_700_000_000_000.0),
                error_kind: Some("provider.free-limit".into()),
                quota: None,
                slots: None,
                next_fallback: Some("nara/glm".into()),
            }],
            next_change_at: Some(1_700_003_600_000.0),
            last_failover: None,
            chain: vec!["nara/glm".into()],
            failover_enabled: true, exclusive_chain: true, allowed_providers: vec![], free_only: false, max_cost_per_million: None, wait_for_reset: true, max_wait_ms: 7_200_000.0,
        })
    }

    async fn provider_health_action(
        &self,
        request: ProviderHealthActionRequest,
    ) -> Result<ProviderHealthActionOutcome, ApiError> {
        self.asked.lock().push(format!("health-action:{}:{}/{}", request.action, request.provider_id, request.model_id));
        Ok(ProviderHealthActionOutcome { ok: true, message: "done".into(), health: self.provider_health().await? })
    }

    async fn factory_snapshot(&self) -> Result<FactorySnapshot, String> {
        self.asked.lock().push("factory:snapshot".into());
        Ok(FactorySnapshot {
            tasks: vec![FactoryTaskRow {
                key: "subagent-task:ses_root:feature".into(),
                root: "ses_root".into(),
                slug: "feature".into(),
                directory: "/w/feature".into(),
                branch: "feat/feature".into(),
                created: 1_790_000_000_000,
                created_by: "ses_root".into(),
                team_tasks: vec![],
            }],
            claims: vec![FactoryClaimRow {
                key: "subagent-claim:ses_root:/w/feature/src/lib.rs".into(),
                root: "ses_root".into(),
                path: "/w/feature/src/lib.rs".into(),
                owner: "build".into(),
                session_id: "ses_child".into(),
                expires: 1_790_000_600_000,
            }],
            team_boards: vec![],
        })
    }

    async fn create_project(&self, request: ProjectCreateRequest) -> Result<ProjectCreateOutcome, ApiError> {
        self.asked.lock().push(format!("project:{:?}:{}", request.mode, request.path));
        if request.path == "/missing" {
            return Err(ApiError::file_not_found_message(
                "/missing",
                "Project folder does not exist: /missing",
            ));
        }
        let already_exists = request.path == "/known";
        Ok(ProjectCreateOutcome {
            project: json!({
                "id": "proj_1", "canonical": request.path, "name": request.name,
                "time": {"created": 1, "updated": 2, "active": 2}, "sandboxes": []
            }),
            already_exists,
            directory_existed: request.mode == ProjectCreateMode::Existing,
            created_directory: request.mode == ProjectCreateMode::Create && !already_exists,
            directory: request.path,
        })
    }

    async fn delete_project(
        &self,
        id: &str,
        request: ProjectDeleteRequest,
    ) -> Result<ProjectDeleteOutcome, ApiError> {
        self.asked
            .lock()
            .push(format!("project-delete:{id}:{}", request.exclude_folders.join(",")));
        match id {
            "global" => Err(ApiError::invalid_request("The global project cannot be deleted.")),
            "missing" => Err(ApiError::project_not_found(id)),
            _ => Ok(ProjectDeleteOutcome { deleted_sessions: 3 }),
        }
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
    // The usage read is an extra too, and answers the same way.
    let r = h.get("/api/rally/usage/records?to=1").await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(r.json()["_tag"], "ServiceUnavailable");
    // And so is the factory snapshot.
    let r = h.get("/api/rally/factory/snapshot").await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(r.header("content-type"), Some("application/json"));
    let v = r.json();
    assert_eq!(v["_tag"], "ServiceUnavailable");
    assert!(v["message"].as_str().is_some_and(|m| !m.is_empty()), "{v}");
    // And project creation: an old server must say so, not 404 like a typo.
    let r = h
        .req("POST", "/api/rally/project", Some(json!({ "path": "/x", "mode": "existing" })))
        .await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(r.json()["_tag"], "ServiceUnavailable");
    // Project deletion too — a 404 here would read as "already gone".
    let r = h.req("DELETE", "/api/rally/project/proj_1", None).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(r.json()["_tag"], "ServiceUnavailable");
}

#[tokio::test]
async fn import_endpoints_require_auth() {
    // `build_router` wraps the whole router, extras included, in the gate middleware: no credentials, no answer.
    let h = harness(Some(PASSWORD));
    for (method, path) in [
        ("GET", "/api/rally/import/sources"),
        ("POST", "/api/rally/import"),
        ("GET", "/api/rally/usage/records?to=1"),
        ("GET", "/api/rally/factory/snapshot"),
        ("POST", "/api/rally/project"),
        ("DELETE", "/api/rally/project/proj_1"),
    ] {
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
async fn a_registered_usage_read_answers_the_camel_case_wire_shape() {
    // The TUI decodes `providerID`/`modelID`/`sessionID`/`timeCreated` and the nested cache object; a rename on
    // either side must fail here. `from` is optional (all time), `to` is required.
    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());

    let r = h.get("/api/rally/usage/records?from=100&to=200").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.json(),
        json!({
            "records": [{
                "providerID": "opencode", "modelID": "gpt-5.6-sol", "sessionID": "ses_1",
                "timeCreated": 1_790_000_000_000i64,
                "tokens": {"input": 1000, "output": 200, "reasoning": 30, "cache": {"read": 400, "write": 50}},
                "cost": 0.25
            }]
        })
    );
    assert_eq!(fake.asked.lock().as_slice(), ["usage:Some(100):200"]);

    // No `from`: all time, and the implementation is told so.
    let r = h.get("/api/rally/usage/records?to=200").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(fake.asked.lock().as_slice(), ["usage:Some(100):200", "usage:None:200"]);
}

#[tokio::test]
async fn a_usage_read_without_to_is_a_400_invalid_request() {
    // A range always has an end, and a malformed query must be the usual JSON 400 rather than axum's plain text.
    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());
    for query in ["", "?from=100", "?to=not-a-number"] {
        let r = h.get(&format!("/api/rally/usage/records{query}")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{query}");
        let v = r.json();
        assert_eq!(v["_tag"], "InvalidRequestError", "{query}: {v}");
        assert!(v["message"].as_str().is_some_and(|m| !m.is_empty()), "{query}: {v}");
    }
    assert!(fake.asked.lock().is_empty(), "a malformed query never reaches the implementation");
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
    let r = h.req("POST", "/api/rally/usage/records?to=1", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = h.req("POST", "/api/rally/factory/snapshot", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = h.get("/api/rally/project").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.body.is_empty());
}

#[tokio::test]
async fn a_registered_factory_snapshot_answers_the_camel_case_wire_shape() {
    // The Factory tab decodes `tasks[].createdBy` and `claims[].sessionID`; a rename on either side must fail here
    // first, and nothing outside the two prefixes may appear.
    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());

    let r = h.get("/api/rally/factory/snapshot").await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.header("content-type"), Some("application/json"));
    let v = r.json();
    assert_eq!(
        v,
        json!({
            "tasks": [{
                "key": "subagent-task:ses_root:feature", "root": "ses_root", "slug": "feature",
                "directory": "/w/feature", "branch": "feat/feature",
                "created": 1_790_000_000_000i64, "createdBy": "ses_root"
            }],
            "claims": [{
                "key": "subagent-claim:ses_root:/w/feature/src/lib.rs", "root": "ses_root",
                "path": "/w/feature/src/lib.rs", "owner": "build", "sessionID": "ses_child",
                "expires": 1_790_000_600_000u64
            }]
        })
    );
    // Exactly the two envelope keys, nothing else smuggled in beside them.
    assert_eq!(v.as_object().unwrap().len(), 2);
    assert_eq!(fake.asked.lock().as_slice(), ["factory:snapshot"]);
}

#[tokio::test]
async fn creating_a_project_answers_the_project_row_plus_outcome_flags() {
    // The GUI renders the row like a `GET /api/project` item and reads the
    // flags to say "created" vs "already in your projects" honestly.
    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());

    let r = h
        .req(
            "POST",
            "/api/rally/project",
            Some(json!({ "name": "App", "path": "/home/me/app", "mode": "create", "gitInit": true })),
        )
        .await;
    assert_eq!(r.status, StatusCode::CREATED);
    let v = r.json();
    assert_eq!(v["id"], "proj_1");
    assert_eq!(v["canonical"], "/home/me/app");
    assert_eq!(v["name"], "App");
    assert_eq!(v["alreadyExists"], false);
    assert_eq!(v["directoryExisted"], false);
    assert_eq!(v["createdDirectory"], true);
    assert_eq!(v["directory"], "/home/me/app");

    // Already registered: 200, same row, flag set — never a duplicate.
    let r = h
        .req("POST", "/api/rally/project", Some(json!({ "path": "/known", "mode": "existing" })))
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["alreadyExists"], true);
    assert_eq!(r.json()["directoryExisted"], true);

    assert_eq!(fake.asked.lock().as_slice(), ["project:Create:/home/me/app", "project:Existing:/known"]);
}

#[tokio::test]
async fn project_creation_errors_are_typed_and_malformed_bodies_are_400() {
    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());

    // Implementation errors keep their status/tag/message for the form.
    let r = h
        .req("POST", "/api/rally/project", Some(json!({ "path": "/missing", "mode": "existing" })))
        .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let v = r.json();
    assert_eq!(v["_tag"], "FileNotFoundError");
    assert!(v["message"].as_str().unwrap().contains("does not exist"), "{v}");

    // Missing/unknown mode or path never reaches the implementation.
    for body in [
        json!({ "path": "/x" }),
        json!({ "mode": "existing" }),
        json!({ "path": "/x", "mode": "sideways" }),
    ] {
        let r = h.req("POST", "/api/rally/project", Some(body.clone())).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(r.json()["_tag"], "InvalidRequestError", "{body}");
    }
    assert_eq!(fake.asked.lock().as_slice(), ["project:Existing:/missing"]);
}

#[tokio::test]
async fn provider_health_answers_sanitized_camel_case_and_requires_auth() {
    // Unregistered: 501, never 404. Registered: sanitized rows only — no quota object when
    // unknown, no credentials/URLs anywhere in the payload.
    let h = harness(Some(PASSWORD));
    let r = h.get("/api/rally/provider-health").await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    let r = h.send(Request::builder().method("GET").uri("/api/rally/provider-health").body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());
    let r = h.get("/api/rally/provider-health").await;
    assert_eq!(r.status, StatusCode::OK);
    let v = r.json();
    assert_eq!(v["records"][0]["providerID"], "opencode");
    assert_eq!(v["records"][0]["state"], "quota_exhausted");
    assert_eq!(v["records"][0]["nextFallback"], "nara/glm");
    assert!(v["records"][0].get("quota").is_none(), "unknown quota stays absent: {v}");
    assert!(!v.to_string().contains("apiKey") && !v.to_string().contains("baseUrl"), "{v}");

    let r = h
        .req(
            "POST",
            "/api/rally/provider-health/action",
            Some(json!({ "action": "clear_cooldown", "providerID": "opencode", "modelID": "deepseek" })),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["ok"], true);
    assert!(fake.asked.lock().iter().any(|a| a == "health-action:clear_cooldown:opencode/deepseek"));
}

#[tokio::test]
async fn deleting_a_project_answers_the_deleted_thread_count() {
    // The GUI confirm dialog promises "N threads will be deleted"; the
    // answer carries that count in camelCase, and refusals stay typed:
    // `global` is a 400, an unknown id a 404 — never a silent success.
    let fake = Arc::new(Fake { asked: parking_lot::Mutex::new(Vec::new()) });
    let h = harness_with(fake.clone());

    let r = h.req("DELETE", "/api/rally/project/proj_1", None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), json!({ "deletedSessions": 3 }));

    let r = h.req("DELETE", "/api/rally/project/global", None).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.json()["message"].as_str().unwrap().contains("global"), "{}", r.json());

    let r = h.req("DELETE", "/api/rally/project/missing", None).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json()["_tag"], "ProjectNotFoundError");

    // The optional excludeFolders body reaches the implementation (local
    // projects nested in the target keep their threads), and a malformed
    // body is a 400 — never silently treated as "exclude nothing".
    let r = h
        .req(
            "DELETE",
            "/api/rally/project/proj_1",
            Some(json!({ "excludeFolders": ["/home/me/app/local"] })),
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = h
        .req("DELETE", "/api/rally/project/proj_1", Some(json!({ "excludeFolders": "oops" })))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.json());

    assert_eq!(
        fake.asked.lock().as_slice(),
        [
            "project-delete:proj_1:",
            "project-delete:global:",
            "project-delete:missing:",
            "project-delete:proj_1:/home/me/app/local"
        ]
    );
}
