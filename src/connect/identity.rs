//! GitHub identity — the "same account on all my servers" anchor.
//!
//! We don't need an OAuth app: every machine is already signed in with `gh`
//! under the same account. `gh api user` gives us the numeric id + login,
//! which is the account key the relay groups devices under.

use anyhow::{anyhow, Result};
use serde::Deserialize;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub id: u64,
    pub login: String,
}

impl Identity {
    pub fn account(&self) -> String {
        format!("gh:{}", self.id)
    }
}

#[derive(Deserialize)]
struct GhUser {
    id: u64,
    login: String,
}

/// Read the GitHub identity from the installed `gh` CLI.
pub fn github_identity() -> Result<Identity> {
    let out = Command::new("gh")
        .args(["api", "user"])
        .output()
        .map_err(|e| anyhow!("running gh: {e} (is gh installed and signed in?)"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(anyhow!("gh api user failed: {}", err.trim()));
    }
    let user: GhUser = serde_json::from_slice(&out.stdout)
        .map_err(|e| anyhow!("parsing gh api user: {e}"))?;
    Ok(Identity {
        id: user.id,
        login: user.login,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_is_stable() {
        let id = Identity { id: 42, login: "bob".into() };
        assert_eq!(id.account(), "gh:42");
    }

    #[test]
    #[ignore = "requires gh to be signed in"]
    fn reads_real_identity() {
        let id = github_identity().unwrap();
        assert!(!id.login.is_empty());
        assert!(id.id > 0);
    }
}
