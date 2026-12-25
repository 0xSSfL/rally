//! Local Connect config: relay URL, and one registration per account group.
//! Stored as `connect.json` in the app's config folder (never in the repo).
//!
//! A machine can belong to several relay groups (e.g. one per GitHub account),
//! so the config keeps a primary account plus any extra registrations. Old
//! single-account files deserialize unchanged.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::crypto::Keypair;
use crate::protocol::Device;

pub const FILE: &str = "connect.json";
pub const DEFAULT_RELAY: &str = "http://127.0.0.1:7788";

/// One account group this machine registered with the relay.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountState {
    pub account: String,
    pub device: Device,
    /// Base64 X25519 secret — never sent to the relay.
    pub secret: String,
    pub token: String,
}

impl AccountState {
    pub fn keypair(&self) -> Result<Keypair> {
        Keypair::from_secret_b64(&self.secret)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectConfig {
    pub relay: String,
    /// Primary account (the one printed first and used by older commands).
    pub account: String,
    pub device: Device,
    pub secret: String,
    pub token: String,
    /// Additional account groups, when this machine signs in to several.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<AccountState>,
}

impl ConnectConfig {
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join(FILE)
    }

    pub fn load_from(dir: &Path) -> Result<Option<Self>> {
        let path = Self::path_in(dir);
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(&std::fs::read_to_string(path)?)?))
    }

    pub fn save_to(&self, dir: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let path = Self::path_in(dir);
        std::fs::write(&path, serde_json::to_string_pretty(self)?)?;
        // The secret is in here.
        restrict_permissions(&path);
        Ok(path)
    }

    pub fn keypair(&self) -> Result<Keypair> {
        Keypair::from_secret_b64(&self.secret)
    }

    /// Every account group this machine belongs to, primary first.
    pub fn accounts(&self) -> Vec<AccountState> {
        let mut out = Vec::with_capacity(1 + self.extra.len());
        out.push(AccountState {
            account: self.account.clone(),
            device: self.device.clone(),
            secret: self.secret.clone(),
            token: self.token.clone(),
        });
        out.extend(self.extra.iter().cloned());
        out
    }

    /// The registration whose group contains `device_id` (one of our own devices).
    pub fn registration_for(&self, device_id: &str) -> Option<AccountState> {
        self.accounts().into_iter().find(|a| a.device.id == device_id)
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(account: &str, name: &str) -> AccountState {
        AccountState {
            account: account.into(),
            device: Device {
                id: format!("{account}-{name}"),
                name: name.into(),
                public_key: "pk".into(),
                harnesses: vec!["opencode".into()],
                last_seen: 0,
            },
            secret: Keypair::generate().secret_b64(),
            token: format!("token-{account}"),
        }
    }

    fn config() -> ConnectConfig {
        let primary = state("gh:1", "laptop");
        ConnectConfig {
            relay: DEFAULT_RELAY.into(),
            account: primary.account.clone(),
            device: primary.device.clone(),
            secret: primary.secret.clone(),
            token: primary.token.clone(),
            extra: vec![state("personal", "laptop")],
        }
    }

    #[test]
    fn missing_file_is_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(ConnectConfig::load_from(dir.path()).unwrap().is_none());
    }

    #[test]
    fn save_then_load_round_trips_all_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = config();
        let path = cfg.save_to(dir.path()).unwrap();
        assert_eq!(path.file_name().unwrap(), FILE);
        let back = ConnectConfig::load_from(dir.path()).unwrap().unwrap();
        assert_eq!(back.accounts().len(), 2);
        // All keypairs survive the round trip.
        for (a, b) in cfg.accounts().iter().zip(back.accounts()) {
            assert_eq!(a.keypair().unwrap().public_b64(), b.keypair().unwrap().public_b64());
        }
    }

    #[test]
    fn old_single_account_files_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let old = serde_json::json!({
            "relay": DEFAULT_RELAY,
            "account": "gh:1",
            "device": { "id": "d", "name": "n", "public_key": "k", "harnesses": [], "last_seen": 0 },
            "secret": Keypair::generate().secret_b64(),
            "token": "t"
        });
        std::fs::write(ConnectConfig::path_in(dir.path()), old.to_string()).unwrap();
        let cfg = ConnectConfig::load_from(dir.path()).unwrap().unwrap();
        assert_eq!(cfg.accounts().len(), 1);
        assert!(cfg.extra.is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn saved_config_is_not_world_readable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = config().save_to(dir.path()).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "secret must not be group/other readable: {mode:o}");
    }
}
