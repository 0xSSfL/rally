//! Rally Connect: reach your other machines through a self-hosted relay.
//!
//! Every machine signs in with the same GitHub account (read from `gh`),
//! registers with the relay, and tasks travel as encrypted frames. The relay
//! sees only ciphertext.
//!
//! Layering:
//! - [`protocol`] — wire types (devices, frames, task frames)
//! - [`crypto`] — X25519 + AES-GCM sealing
//! - [`client`] — relay HTTP client
//! - [`relay`] — the self-hosted relay server (`rally relay`)
//! - [`chat`] — request/response frames for reading another device's chats
//! - [`http`] — a loopback HTTP proxy that tunnels the TUI to another device's
//!   `rally serve` over the encrypted relay (no SSH)
//! - [`config`] — this device's relay/account/keypair (`connect.json`)
//! - [`identity`] — GitHub account discovery
//! - [`environment`] — relay devices as the login environment list

pub mod chat;
pub mod client;
pub mod config;
pub mod crypto;
pub mod environment;
pub mod fleet;
/// The peer side of `chat.fleetWatch` (`plan/control-plane/live-fleet.md`, F2): holds the watches a
/// driver opened and pushes a fresh snapshot to each on every change the rail draws.
pub mod fleet_watch;
pub mod http;
pub mod identity;
pub mod machines;
pub mod multi;
pub mod presence;
pub mod protocol;
pub mod receive;
pub mod sync;
#[cfg(feature = "relay")]
pub mod relay;

pub use config::{ConnectConfig, DEFAULT_RELAY};
pub use crypto::Keypair;
pub use protocol::{Device, Frame, ONLINE_WINDOW_MS, TaskFrame, now_ms};

/// Build this device's id: stable per (host, nonce). The account is not part of
/// it, so a machine that joins several groups is still one device.
pub fn device_id(host: &str, nonce: u32) -> String {
    format!("{host}-{nonce:08x}")
}
