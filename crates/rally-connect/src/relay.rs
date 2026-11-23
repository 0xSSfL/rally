//! Self-hosted relay (`rally relay`): forwards encrypted frames between the
//! devices of one account, and tracks presence (`last_seen`) on every poll.
//!
//! It stores only ciphertext and public keys — never task content.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::protocol::{Device, DeviceList, Frame, RegisterRequest, RegisterResponse, now_ms};

#[derive(Default)]
pub struct RelayState {
    /// token -> account
    tokens: HashMap<String, String>,
    /// account -> devices
    devices: HashMap<String, Vec<Device>>,
    /// device id -> pending frames
    frames: HashMap<String, Vec<Frame>>,
}

pub type Shared = Arc<Mutex<RelayState>>;

fn make_token() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 24];
    rand::rng().fill_bytes(&mut bytes);
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes)
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

async fn register(State(state): State<Shared>, Json(req): Json<RegisterRequest>) -> Response {
    let token = make_token();
    let mut s = state.lock().unwrap();
    s.tokens.insert(token.clone(), req.account.clone());
    let list = s.devices.entry(req.account).or_default();
    list.retain(|d| d.id != req.device.id);
    let mut device = req.device;
    device.last_seen = now_ms();
    list.push(device);
    Json(RegisterResponse { token }).into_response()
}

#[derive(Deserialize)]
struct TokenQuery {
    token: String,
}

async fn devices(State(state): State<Shared>, Query(q): Query<TokenQuery>) -> Response {
    let s = state.lock().unwrap();
    let Some(account) = s.tokens.get(&q.token) else {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    };
    Json(DeviceList { devices: s.devices.get(account).cloned().unwrap_or_default() }).into_response()
}

async fn frame(State(state): State<Shared>, Json(mut frame): Json<Frame>) -> Response {
    // An id lets a consumer ack exactly what it handled. Old clients send no id;
    // the relay assigns one so both peek and drain still return addressable frames.
    if frame.id.is_empty() {
        frame.id = make_token();
    }
    // Stamped here rather than trusted from the sender: a consumer uses this to tell a
    // reply the local requester is still waiting for from an orphan left by a timeout.
    frame.time = now_ms();
    let mut s = state.lock().unwrap();
    s.frames.entry(frame.to.clone()).or_default().push(frame);
    Json(json!({})).into_response()
}

#[derive(Deserialize)]
struct FramesQuery {
    token: String,
    device: String,
    /// `peek=1` leaves the frames in the queue. Without it, the historic destructive
    /// drain is kept exactly as it was.
    #[serde(default)]
    peek: u8,
}

/// Refresh a device's presence (polling and acking are both proof of life).
fn refresh_seen(s: &mut RelayState, account: &str, device: &str) {
    if let Some(d) = s.devices.get_mut(account).and_then(|list| list.iter_mut().find(|d| d.id == device)) {
        d.last_seen = now_ms();
    }
}

/// Validate that `token` owns `device`. Shared by `/v1/frames` and `/v1/ack`.
fn owned_account(s: &RelayState, token: &str, device: &str) -> std::result::Result<String, Response> {
    let account = s.tokens.get(token).cloned().ok_or_else(|| error(StatusCode::UNAUTHORIZED, "unauthorized"))?;
    let owns = s.devices.get(&account).is_some_and(|list| list.iter().any(|d| d.id == device));
    if !owns {
        return Err(error(StatusCode::FORBIDDEN, "device not in account"));
    }
    Ok(account)
}

async fn frames(State(state): State<Shared>, Query(q): Query<FramesQuery>) -> Response {
    let mut s = state.lock().unwrap();
    let account = match owned_account(&s, &q.token, &q.device) {
        Ok(account) => account,
        Err(resp) => return resp,
    };
    // Polling is the presence heartbeat: the device is alive right now.
    refresh_seen(&mut s, &account, &q.device);
    let pending = if q.peek != 0 {
        // Non-destructive: the requester in `chat::request` needs to be able to
        // leave SyncFrames and unrelated frames for the `rally serve` heartbeat.
        s.frames.get(&q.device).cloned().unwrap_or_default()
    } else {
        s.frames.remove(&q.device).unwrap_or_default()
    };
    Json(pending).into_response()
}

#[derive(Deserialize)]
struct AckBody {
    token: String,
    device: String,
    ids: Vec<String>,
}

/// Remove exactly the acked ids. Unknown ids are a no-op, so a double-ack (two
/// pollers seeing the same frame) is harmless.
async fn ack(State(state): State<Shared>, Json(body): Json<AckBody>) -> Response {
    let mut s = state.lock().unwrap();
    let account = match owned_account(&s, &body.token, &body.device) {
        Ok(account) => account,
        Err(resp) => return resp,
    };
    refresh_seen(&mut s, &account, &body.device);
    if let Some(list) = s.frames.get_mut(&body.device) {
        list.retain(|f| !body.ids.contains(&f.id));
    }
    Json(json!({})).into_response()
}

async fn health() -> Json<Value> {
    Json(json!({ "ok": true, "service": "rally-relay" }))
}

pub fn router(state: Shared) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/register", post(register))
        .route("/v1/devices", get(devices))
        .route("/v1/frame", post(frame))
        .route("/v1/frames", get(frames))
        .route("/v1/ack", post(ack))
        .with_state(state)
}

pub fn state() -> Shared {
    Arc::new(Mutex::new(RelayState::default()))
}

/// Serve the relay until the process stops.
pub async fn run(hostname: &str, port: u16) -> anyhow::Result<()> {
    let addr = format!("{hostname}:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    // Print the *bound* address, so `--port 0` tells the caller which port it
    // got. Tests and scripts rely on this to avoid picking a port up front and
    // racing another process for it.
    let bound = listener.local_addr()?;
    println!("rally relay listening on http://{bound}");
    axum::serve(listener, router(state())).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    /// Drive the real router so query-string and JSON-body decoding are exercised too.
    async fn call(app: axum::Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut builder = Request::builder().method(method).uri(uri);
        if body.is_some() {
            builder = builder.header("content-type", "application/json");
        }
        let body = body
            .map(|v| Body::from(serde_json::to_vec(&v).unwrap()))
            .unwrap_or_else(Body::empty);
        let resp = app.oneshot(builder.body(body).unwrap()).await.unwrap();
        let status = resp.status();
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, json)
    }

    async fn register(app: &axum::Router, account: &str, device: &str) -> String {
        let (_, out) = call(
            app.clone(),
            "POST",
            "/v1/register",
            Some(json!({
                "account": account,
                "device": { "id": device, "name": device, "public_key": "k", "harnesses": [], "last_seen": 0 },
            })),
        )
        .await;
        out["token"].as_str().unwrap().to_string()
    }

    #[tokio::test]
    async fn peek_does_not_remove_frames_and_ack_does() {
        let state = state();
        let app = router(state.clone());
        let token = register(&app, "gh:1", "a").await;
        call(app.clone(), "POST", "/v1/frame", Some(json!({"from":"b","to":"a","ciphertext":"ct"}))).await;

        let uri = format!("/v1/frames?token={token}&device=a&peek=1");
        let (status, first) = call(app.clone(), "GET", &uri, None).await;
        assert_eq!(status, StatusCode::OK);
        let frames = first.as_array().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["ciphertext"], "ct");
        let id = frames[0]["id"].as_str().unwrap().to_string();
        assert!(!id.is_empty(), "the relay must assign an id");
        // The relay stamps arrival time, which the heartbeat uses to spare a fresh reply.
        let stamped = frames[0]["time"].as_u64().unwrap_or(0);
        assert!(stamped > 0, "the relay must stamp the frame time");

        // Presence is refreshed on the peek path.
        assert!(state.lock().unwrap().devices["gh:1"][0].last_seen > 0);

        // A second peek sees the same frame and the same id.
        let (_, second) = call(app.clone(), "GET", &uri, None).await;
        assert_eq!(second, first);

        // Ack removes exactly that id.
        let (status, _) = call(
            app.clone(),
            "POST",
            "/v1/ack",
            Some(json!({"token": token, "device": "a", "ids": [id]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (_, third) = call(app.clone(), "GET", &uri, None).await;
        assert!(third.as_array().unwrap().is_empty(), "acked frames must be gone: {third}");
    }

    #[tokio::test]
    async fn without_peek_the_historic_drain_still_removes() {
        let state = state();
        let app = router(state.clone());
        let token = register(&app, "gh:1", "a").await;
        call(app.clone(), "POST", "/v1/frame", Some(json!({"from":"b","to":"a","ciphertext":"ct"}))).await;

        let uri = format!("/v1/frames?token={token}&device=a");
        let (_, first) = call(app.clone(), "GET", &uri, None).await;
        assert_eq!(first.as_array().unwrap().len(), 1);
        let (_, second) = call(app.clone(), "GET", &uri, None).await;
        assert!(second.as_array().unwrap().is_empty(), "plain poll still drains");
    }

    #[tokio::test]
    async fn ack_checks_ownership_and_unknown_ids_are_noops() {
        let state = state();
        let app = router(state.clone());
        let token_a = register(&app, "gh:1", "a").await;
        let token_b = register(&app, "gh:2", "b").await;
        call(app.clone(), "POST", "/v1/frame", Some(json!({"from":"b","to":"a","ciphertext":"ct"}))).await;
        let (_, frames) = call(app.clone(), "GET", &format!("/v1/frames?token={token_a}&device=a&peek=1"), None).await;
        let id = frames[0]["id"].as_str().unwrap().to_string();

        // A token from another account cannot ack this device's frames.
        let (status, _) = call(
            app.clone(),
            "POST",
            "/v1/ack",
            Some(json!({"token": token_b, "device": "a", "ids": [id]})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // An unknown id changes nothing.
        call(app.clone(), "POST", "/v1/ack", Some(json!({"token": token_a, "device": "a", "ids": ["nope"]}))).await;
        let (_, still) = call(app.clone(), "GET", &format!("/v1/frames?token={token_a}&device=a&peek=1"), None).await;
        assert_eq!(still, frames);
    }

    #[test]
    fn tokens_are_unique_and_url_safe() {
        let a = make_token();
        let b = make_token();
        assert_ne!(a, b);
        assert!(!a.contains('+') && !a.contains('/') && !a.contains('='));
    }

    #[test]
    fn registration_replaces_the_same_device_id() {
        let state = state();
        {
            let mut s = state.lock().unwrap();
            let token = make_token();
            s.tokens.insert(token.clone(), "gh:1".into());
            let mut d = Device {
                id: "dev".into(),
                name: "old".into(),
                public_key: "k".into(),
                harnesses: vec![],
                last_seen: 0,
            };
            s.devices.entry("gh:1".into()).or_default().push(d.clone());
            d.name = "new".into();
            let list = s.devices.get_mut("gh:1").unwrap();
            list.retain(|x| x.id != d.id);
            list.push(d);
        }
        let s = state.lock().unwrap();
        let list = s.devices.get("gh:1").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "new");
    }
}
