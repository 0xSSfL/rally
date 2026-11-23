//! Relay client (HTTP JSON): register a device, list the account's devices,
//! push a frame, drain this device's frames.

use anyhow::Result;
use serde::de::DeserializeOwned;

use crate::protocol::{Device, DeviceList, Frame, RegisterRequest, RegisterResponse};

fn url(relay: &str, path: &str) -> String {
    format!("{}{}", relay.trim_end_matches('/'), path)
}

async fn post<T: DeserializeOwned>(relay: &str, path: &str, body: &impl serde::Serialize) -> Result<T> {
    let resp = reqwest::Client::new()
        .post(url(relay, path))
        .json(body)
        .send()
        .await?
        .error_for_status()?;
    Ok(resp.json::<T>().await?)
}

async fn get<T: DeserializeOwned>(relay: &str, path: &str, query: &[(&str, &str)]) -> Result<T> {
    let resp = reqwest::Client::new()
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
