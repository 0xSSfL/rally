//! Relay client (HTTP JSON): register a device, list the account's devices,
//! push a frame, drain this device's frames.

use std::sync::OnceLock;

use anyhow::Result;
use serde::de::DeserializeOwned;

use crate::protocol::{Device, DeviceList, Frame, RegisterRequest, RegisterResponse};

fn url(relay: &str, path: &str) -> String {
    format!("{}{}", relay.trim_end_matches('/'), path)
}

/// The one HTTP client every relay call shares, so polling reuses its connection pool and TLS
/// session cache instead of paying a fresh handshake per frame poll.
///
/// Built from [`reqwest::Client::builder`] rather than `rally_util::http::client_builder()` on
/// purpose: that helper lives in a crate this one does not depend on, and its custom certificate
/// trust exists for provider/HTTPS traffic. A relay is usually a plain `http://` endpoint on the
/// user's own machine, so keeping reqwest's defaults preserves the exact TLS behaviour this module
/// had when it built a client per request.
///
/// The `Result` (rather than a panicking `Client::new()`) keeps a TLS-backend failure a normal
/// transport error for the caller instead of a panic inside an async task.
fn client() -> Result<&'static reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let built = reqwest::Client::builder().build()?;
    // A concurrent caller may have won the race; use whichever client landed first so every
    // request in the process shares one pool.
    Ok(CLIENT.get_or_init(|| built))
}

async fn post<T: DeserializeOwned>(relay: &str, path: &str, body: &impl serde::Serialize) -> Result<T> {
    let resp = client()?
        .post(url(relay, path))
        .json(body)
        .send()
        .await?
        .error_for_status()?;
    Ok(resp.json::<T>().await?)
}

async fn get<T: DeserializeOwned>(relay: &str, path: &str, query: &[(&str, &str)]) -> Result<T> {
    let resp = client()?
        .get(url(relay, path))
        .query(query)
        .send()
        .await?
        .error_for_status()?;
    Ok(resp.json::<T>().await?)
}

/// Register (or refresh) this device and return the account token.
pub async fn register(relay: &str, account: &str, device: Device) -> Result<String> {
    let out: RegisterResponse = post(
        relay,
        "/v1/register",
        &RegisterRequest { account: account.to_string(), device },
    )
    .await?;
    Ok(out.token)
}

pub async fn devices(relay: &str, token: &str) -> Result<Vec<Device>> {
    let out: DeviceList = get(relay, "/v1/devices", &[("token", token)]).await?;
    Ok(out.devices)
}

pub async fn send_frame(relay: &str, frame: &Frame) -> Result<()> {
    let _: serde_json::Value = post(relay, "/v1/frame", frame).await?;
    Ok(())
}

pub async fn poll_frames(relay: &str, token: &str, device: &str) -> Result<Vec<Frame>> {
    get(relay, "/v1/frames", &[("token", token), ("device", device)]).await
}

/// Peek at pending frames without removing them. A request/response requester
/// uses this so its own `rally serve` heartbeat cannot drain the reply first;
/// only frames explicitly consumed by the caller are acked.
pub async fn poll_frames_peek(relay: &str, token: &str, device: &str) -> Result<Vec<Frame>> {
    get(relay, "/v1/frames", &[("token", token), ("device", device), ("peek", "1")]).await
}

/// Remove exactly the frames this caller handled. Unknown ids are a no-op.
pub async fn ack_frames(relay: &str, token: &str, device: &str, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let _: serde_json::Value = post(
        relay,
        "/v1/ack",
        &serde_json::json!({ "token": token, "device": device, "ids": ids }),
    )
    .await?;
    Ok(())
}
