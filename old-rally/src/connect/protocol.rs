//! Wire protocol for the relay (JSON over HTTP).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub public_key: String,
    /// Provider ids installed on the device ( reported by `connect setup` ).
    #[serde(default)]
    pub harnesses: Vec<String>,
    /// Last time the device was seen by the relay (epoch millis).
    #[serde(default)]
    pub last_seen: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Frame {
    pub from: String,
    pub to: String,
    /// Base64 AES-GCM ciphertext; the relay never sees plaintext.
    pub ciphertext: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub account: String,
    pub device: Device,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterResponse {
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceList {
    pub devices: Vec<Device>,
}

/// A task sent to another device. These are serialized to JSON then encrypted
/// into a Frame's ciphertext, so only the recipient can read them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum TaskFrame {
    #[serde(rename = "task.start")]
    Start {
        id: String,
        prompt: String,
        provider: String,
        model: Option<String>,
    },
    #[serde(rename = "task.chunk")]
    Chunk { id: String, text: String },
    #[serde(rename = "task.done")]
    Done { id: String, ok: bool },
}
