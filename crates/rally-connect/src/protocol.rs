//! Wire protocol for the relay (JSON over HTTP).
//!
//! The relay groups devices by account and forwards opaque frames between
//! them. It never sees task content: a frame's `ciphertext` is AES-GCM sealed
//! to the recipient's X25519 public key.

use serde::{Deserialize, Serialize};

/// A machine signed in to the same account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// Base64 X25519 public key. The relay only stores it.
    pub public_key: String,
    /// Agent CLIs installed on the device, reported by `rally connect setup`.
    #[serde(default)]
    pub harnesses: Vec<String>,
    /// Last time the relay saw the device (epoch millis), refreshed on poll.
    #[serde(default)]
    pub last_seen: u64,
}

/// One encrypted message between two devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    pub from: String,
    pub to: String,
    /// Base64 AES-GCM ciphertext (12-byte nonce prefix); the relay never sees plaintext.
    pub ciphertext: String,
    /// Assigned by the relay on `POST /v1/frame`. Old frames have no id; `#[serde(default)]`
    /// keeps those payloads (and older peers) readable. A consumer acks by id.
    #[serde(default)]
    pub id: String,
    /// When the relay accepted the frame (epoch millis), also assigned on `POST /v1/frame`.
    /// Consumers that defer an ack (the heartbeat leaves a fresh `chat.response` for the local
    /// requester) need an age to decide when an unclaimed frame is an orphan. `0` on frames
    /// from older peers or relays that predate the field.
    #[serde(default)]
    pub time: u64,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceList {
    #[serde(default)]
    pub devices: Vec<Device>,
}

/// A task sent to another device. Serialized to JSON, then encrypted into a
/// [`Frame`]'s ciphertext, so only the recipient can read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum TaskFrame {
    #[serde(rename = "task.start")]
    Start {
        id: String,
        prompt: String,
        provider: String,
        #[serde(default)]
        model: Option<String>,
    },
    #[serde(rename = "task.chunk")]
    Chunk { id: String, text: String },
    #[serde(rename = "task.done")]
    Done { id: String, ok: bool },
}

impl TaskFrame {
    pub fn id(&self) -> &str {
        match self {
            TaskFrame::Start { id, .. } | TaskFrame::Chunk { id, .. } | TaskFrame::Done { id, .. } => id,
        }
    }
}

/// How recently a device must have polled to count as online.
pub const ONLINE_WINDOW_MS: u64 = 15_000;

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_defaults_missing_presence_fields() {
        let d: Device = serde_json::from_str(r#"{"id":"a","name":"n","public_key":"k"}"#).unwrap();
        assert!(d.harnesses.is_empty());
        assert_eq!(d.last_seen, 0);
    }

    #[test]
    fn task_frames_round_trip_with_kind_tag() {
        let start = TaskFrame::Start {
            id: "task-1".into(),
            prompt: "hi".into(),
            provider: "opencode".into(),
            model: None,
        };
        let json = serde_json::to_value(&start).unwrap();
        assert_eq!(json["kind"], "task.start");
        let back: TaskFrame = serde_json::from_value(json).unwrap();
        assert_eq!(back, start);
        assert_eq!(back.id(), "task-1");
    }

    #[test]
    fn empty_device_list_parses() {
        let list: DeviceList = serde_json::from_str("{}").unwrap();
        assert!(list.devices.is_empty());
    }
}
