//! Local Connect config: identity, relay URL, keypair and token.
//! Stored in ~/.config/rally/connect.json (outside the repo).

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::connect::crypto::Keypair;
use crate::connect::protocol::Device;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectConfig {
    pub relay: String,
    pub account: String,
    pub device: Device,
    /// X25519 secret bytes (base64) — never sent to the relay.
    pub secret: String,
    pub token: String,
}

impl ConnectConfig {
    pub fn path() -> PathBuf {
        crate::config::Rally::dir_for().join("connect.json")
    }

    pub fn load() -> Result<Option<Self>> {
        let path = Self::path();
        if !path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)?;
        Ok(Some(serde_json::from_str(&text)?))
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    pub fn keypair(&self) -> Result<Keypair> {
        let bytes = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            &self.secret,
        )?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow!("bad connect secret"))?;
        Ok(Keypair::from_secret_bytes(arr))
    }
}
