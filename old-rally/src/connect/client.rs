//! Relay client — uses ureq (already a dependency).

use anyhow::{anyhow, Result};

use crate::connect::protocol::{
    Device, DeviceList, Frame, RegisterRequest, RegisterResponse,
};

pub fn register(relay: &str, account: &str, device: Device) -> Result<String> {
    let url = format!("{}/v1/register", relay.trim_end_matches('/'));
    let body = serde_json::to_string(&RegisterRequest {
        account: account.to_string(),
        device,
    })?;
    let resp = ureq::post(&url).send(body)?;
    let text = resp.into_body().read_to_string()?;
    let out: RegisterResponse = serde_json::from_str(&text)?;
    Ok(out.token)
}

pub fn devices(relay: &str, token: &str) -> Result<Vec<Device>> {
    let url = format!("{}/v1/devices", relay.trim_end_matches('/'));
    let resp = ureq::get(&url).query("token", token).call()?;
    let text = resp.into_body().read_to_string()?;
    let out: DeviceList = serde_json::from_str(&text)?;
    Ok(out.devices)
}

pub fn send_frame(relay: &str, frame: &Frame) -> Result<()> {
    let url = format!("{}/v1/frame", relay.trim_end_matches('/'));
    let body = serde_json::to_string(frame)?;
    ureq::post(&url).send(body)?;
    Ok(())
}

pub fn poll_frames(relay: &str, token: &str, device: &str) -> Result<Vec<Frame>> {
    let url = format!("{}/v1/frames", relay.trim_end_matches('/'));
    let resp = ureq::get(&url)
        .query("token", token)
        .query("device", device)
        .call()?;
    let text = resp.into_body().read_to_string()?;
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&text).map_err(|e| anyhow!("parse frames: {e}"))
}
