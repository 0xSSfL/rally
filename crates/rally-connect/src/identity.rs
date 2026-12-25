//! Account identity — the "same group on all my machines" anchor.
//!
//! By default each machine reads its GitHub id from `gh api user`. That breaks
//! when your machines are signed in to different GitHub accounts (a server on
//! `example-account`, a laptop on a personal account) — they end up in separate
//! relay groups and never see each other.
//!
//! Set an explicit, shared key instead. It can be anything you like, and it
//! can be several keys separated by commas (one machine can belong to more
//! than one group):
//!
//! ```sh
//! RALLY_CONNECT_ACCOUNT=personal rally connect setup --relay http://relay:7788
//! rally connect setup --account personal --account work --relay http://relay:7788
//! ```
//!
//! Every machine given the same key lands in the same relay group. Without an
//! override, `gh` is used as before.

use anyhow::{anyhow, Result};
use serde::Deserialize;

/// `RALLY_CONNECT_ACCOUNT`: comma-separated shared group keys (overrides `gh`).
pub const ACCOUNT_ENV: &str = "RALLY_CONNECT_ACCOUNT";
/// `RALLY_CONNECT_LOGIN`: display name to print for an overridden identity.
pub const LOGIN_ENV: &str = "RALLY_CONNECT_LOGIN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub account: String,
    pub login: String,
}

impl Identity {
    pub fn account(&self) -> String {
        self.account.clone()
    }
}

#[derive(Deserialize)]
pub struct GhUser {
    id: u64,
    login: String,
}

impl From<GhUser> for Identity {
    fn from(user: GhUser) -> Self {
        Self { account: format!("gh:{}", user.id), login: user.login }
    }
}

/// The account keys this machine belongs to. Explicit keys win over `gh`.
///
/// `gh:<id>` keys are normalized to the numeric id's canonical form; any
/// other string is used verbatim, so two machines can share a made-up key.
pub async fn accounts() -> Result<Vec<Identity>> {
    if let Ok(raw) = std::env::var(ACCOUNT_ENV) {
        let list = parse_keys(&raw)?;
        if !list.is_empty() {
            let login = std::env::var(LOGIN_ENV).unwrap_or_else(|_| "connect".to_string());
            return Ok(list.into_iter().map(|account| Identity { account, login: login.clone() }).collect());
        }
    }
    Ok(vec![github_identity().await?.into()])
}

/// Read the default identity from the installed, signed-in `gh` CLI.
pub async fn github_identity() -> Result<GhUser> {
    let out = tokio::process::Command::new("gh")
        .args(["api", "user"])
        .output()
        .await
        .map_err(|e| anyhow!("running gh: {e} (is gh installed and signed in?)"))?;
    if !out.status.success() {
        return Err(anyhow!(
            "gh api user failed: {} (sign in with `gh auth login`, or set {ACCOUNT_ENV}=<shared-key>)",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| anyhow!("parsing gh api user: {e}"))
}

/// Split a comma/space separated list, ignoring empties. `gh:123` and `123`
/// both become `gh:123` so the same account is named consistently.
pub fn parse_keys(raw: &str) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for part in raw.split([',', ' ']).map(str::trim).filter(|s| !s.is_empty()) {
        let canonical = match part.strip_prefix("gh:").or_else(|| part.parse::<u64>().ok().map(|_| part)) {
            Some(digits) => {
                let id: u64 = digits.parse().map_err(|_| anyhow!("{ACCOUNT_ENV}={part} is not a numeric id"))?;
                format!("gh:{id}")
            }
            None => part.to_string(),
        };
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arbitrary_shared_keys_are_kept_verbatim() {
        assert_eq!(parse_keys("personal").unwrap(), vec!["personal"]);
        assert_eq!(parse_keys("personal,work").unwrap(), vec!["personal", "work"]);
    }

    #[test]
    fn gh_ids_are_canonicalized_and_deduplicated() {
        assert_eq!(parse_keys("gh:7,7,gh:7").unwrap(), vec!["gh:7"]);
    }

    #[test]
    fn empty_input_is_no_keys() {
        assert!(parse_keys(" , , ").unwrap().is_empty());
    }
}
