//! Owner sandbox policy + network-denial registry (P2/P3, phase 119 design).
//!
//! The policy file is rally-owned: `$XDG_CONFIG_HOME/rally/sandbox-policy.json`
//! (or `~/.config/rally/sandbox-policy.json`). It is the *only* place network
//! access can be loosened. A repo-committed `workspace/.rally/sandbox.json` may
//! only tighten (add `deniedDomains`); every loosening key in it is ignored, so
//! a cloned repo can never grant itself network, SSH-agent or auto-allow.
//!
//! Denials recorded by the host-side proxy ([`super::sandbox_proxy`]) live in
//! an in-memory registry the backend/GUI consume as approval cards:
//! `allow_once` registers the host for that workspace+session in memory,
//! `always` persists it into the owner policy file, `deny` just marks it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Owner policy. All-default = P1 behaviour (no network, no SSH agent).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SandboxPolicy {
    /// Exact hosts (`api.example.com`, `1.2.3.4`) or wildcards (`*.example.com`,
    /// subdomains only, never the apex, never an IP).
    #[serde(alias = "allowed_domains")]
    pub allowed_domains: Vec<String>,
    /// Same shapes; a denied match always wins over an allowed match.
    #[serde(alias = "denied_domains")]
    pub denied_domains: Vec<String>,
    /// Ports on localhost (`localhost`, `127.0.0.1`, `::1`) reachable via the proxy.
    #[serde(alias = "allow_local_ports")]
    pub allow_local_ports: Vec<u16>,
    /// Bind the owner's `SSH_AUTH_SOCK` into the jail. Default off.
    #[serde(alias = "allow_ssh_agent")]
    pub allow_ssh_agent: bool,
    /// Backend/GUI consume this (auto-allow bash permission when sandboxed);
    /// the engine itself does not act on it.
    #[serde(alias = "auto_allow_bash")]
    pub auto_allow_bash: bool,
}

/// One blocked network attempt, as an approval card. `status` is one of
/// `pending | allowed_once | always | denied`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxDenial {
    pub id: String,
    pub host: String,
    pub port: u16,
    pub command: String,
    pub cwd: String,
    pub workspace: String,
    pub session_id: Option<String>,
    pub created_at_ms: u64,
    pub status: String,
}

/// `$XDG_CONFIG_HOME/rally/sandbox-policy.json`, falling back to
/// `~/.config/rally/sandbox-policy.json`. `None` when neither var is usable.
pub fn policy_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join("rally").join("sandbox-policy.json"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config").join("rally").join("sandbox-policy.json"))
}

/// The owner policy, read fresh on every call so an `always` decision (or a
/// hand edit) applies to the next command without a restart. A missing or
/// unreadable/corrupt file is the all-default (fail-closed) policy, never an
/// error that would block — or silently widen — a command.
pub fn policy() -> SandboxPolicy {
    policy_path().map(|path| policy_at(&path)).unwrap_or_default()
}

pub(crate) fn policy_at(path: &Path) -> SandboxPolicy {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Persist the owner policy atomically (temp file in the same directory +
/// rename), mode `0600`, creating only rally's own config directory.
pub fn save_policy(policy: &SandboxPolicy) -> Result<(), String> {
    let path = policy_path().ok_or("cannot locate rally config directory (XDG_CONFIG_HOME and HOME are both unset)")?;
    save_policy_at(&path, policy)
}

pub(crate) fn save_policy_at(path: &Path, policy: &SandboxPolicy) -> Result<(), String> {
    let dir = path.parent().ok_or("sandbox policy path has no parent directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let text = serde_json::to_string_pretty(policy).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".sandbox-policy.json.tmp-{}", std::process::id()));
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        file.write_all(text.as_bytes()).and_then(|()| file.write_all(b"\n")).map_err(|e| e.to_string())?;
        let _ = file.sync_all();
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("rename policy into {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Repo-committed tightening: only `deniedDomains` is honoured from
/// `workspace/.rally/sandbox.json`. `allowedDomains`, `allowSshAgent`,
/// `autoAllowBash`, `allowLocalPorts` (and anything else) are ignored — a
/// cloned repo must not loosen its own jail.
pub(crate) fn apply_repo_tighten(policy: &mut SandboxPolicy, workspace: &Path) {
    let path = workspace.join(".rally").join("sandbox.json");
    if let Ok(text) = std::fs::read_to_string(&path) {
        apply_repo_tighten_json(policy, &text);
    }
}

pub(crate) fn apply_repo_tighten_json(policy: &mut SandboxPolicy, text: &str) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else { return };
    for key in ["deniedDomains", "denied_domains"] {
        if let Some(list) = value.get(key).and_then(|v| v.as_array()) {
            for item in list.iter().filter_map(|v| v.as_str()) {
                let host = normalize_host(item);
                if !host.is_empty() && !policy.denied_domains.iter().any(|d| normalize_host(d) == host) {
                    policy.denied_domains.push(host);
                }
            }
        }
    }
}

/// Lowercase, strip a trailing dot and surrounding brackets (IPv6 literals).
pub(crate) fn normalize_host(host: &str) -> String {
    host.trim().trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase()
}

fn is_ip(host: &str) -> bool {
    host.parse::<std::net::IpAddr>().is_ok()
}

fn is_localhost(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "::1") || host.ends_with(".localhost")
}

/// One allow/deny pattern against a host. `*.example.com` matches subdomains
/// only (not the apex) and never an IP literal, so `*.0.0.1` cannot smuggle
/// `127.0.0.1` past the direct-IP rule.
pub(crate) fn host_matches(pattern: &str, host: &str) -> bool {
    let pattern = normalize_host(pattern);
    let host = normalize_host(host);
    if let Some(suffix) = pattern.strip_prefix("*.") {
        if is_ip(&host) {
            return false;
        }
        return host.len() > suffix.len() + 1 && host.ends_with(suffix) && host.as_bytes()[host.len() - suffix.len() - 1] == b'.';
    }
    pattern == host
}

/// The allowlist decision for one proxy connection. Denied wins. Direct IPs
/// need an exact allowlist entry (or localhost + a declared local port);
/// hostnames need an exact or wildcard entry (or localhost + local port).
pub(crate) fn is_allowed(policy: &SandboxPolicy, host: &str, port: u16) -> bool {
    let host = normalize_host(host);
    if host.is_empty() {
        return false;
    }
    if policy.denied_domains.iter().any(|pattern| host_matches(pattern, &host)) {
        return false;
    }
    if policy.allowed_domains.iter().any(|pattern| host_matches(pattern, &host)) {
        return true;
    }
    is_localhost(&host) && policy.allow_local_ports.contains(&port)
}

// --- Denial registry + session allows -------------------------------------

struct Registry {
    denials: Vec<SandboxDenial>,
    /// `(workspace, session_id, host)` from `allow_once` decisions.
    session_allows: Vec<(String, Option<String>, String)>,
    counter: u64,
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry { denials: Vec::new(), session_allows: Vec::new(), counter: 0 });

const MAX_DENIALS: usize = 200;

/// All recorded denials, oldest first (the approval-card queue).
pub fn denials() -> Vec<SandboxDenial> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner()).denials.clone()
}

/// Record one blocked attempt. Dedupes a still-pending denial for the same
/// host+command (a retry loop must not flood the card queue); returns the
/// denial either way.
pub(crate) fn record_denial(host: &str, port: u16, command: &str, cwd: &str, workspace: &str, session_id: Option<String>) -> SandboxDenial {
    let host = normalize_host(host);
    let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = registry
        .denials
        .iter()
        .find(|d| {
            d.status == "pending" && d.host == host && d.command == command && d.workspace == workspace
                && d.session_id.as_deref() == session_id.as_deref()
        })
    {
        return existing.clone();
    }
    registry.counter += 1;
    let denial = SandboxDenial {
        id: format!("sbx-{}-{}", crate::util::now_ms(), registry.counter),
        host,
        port,
        command: command.to_string(),
        cwd: cwd.to_string(),
        workspace: workspace.to_string(),
        session_id,
        created_at_ms: crate::util::now_ms(),
        status: "pending".to_string(),
    };
    registry.denials.push(denial.clone());
    if registry.denials.len() > MAX_DENIALS {
        let excess = registry.denials.len() - MAX_DENIALS;
        registry.denials.drain(..excess);
    }
    denial
}

/// Hosts allowed once for this workspace (and session, when both sides name
/// one). Folded into the effective policy by `sandbox::plan`.
pub(crate) fn session_allows(workspace: &str, session_id: Option<&str>) -> Vec<String> {
    let registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    registry
        .session_allows
        .iter()
        .filter(|(ws, session, _)| {
            // Scoped to the agent/session that was approved: a session-bound
            // allow never grants another session (or a session-less command),
            // and a session-less allow is workspace-only, never global.
            ws == workspace && (session.is_none() || session.as_deref() == session_id)
        })
        .map(|(_, _, host)| host.clone())
        .collect()
}

/// Resolve one denial card: `allow_once` (in-memory, workspace+session),
/// `always` (persist host into the owner policy file), or `deny`.
/// Re-resolving with the same outcome is idempotent; an unknown id or action
/// is an error. Resolving an already-resolved card with a *different* action
/// applies the new action (the owner changed their mind).
pub fn resolve_denial(id: &str, action: &str) -> Result<SandboxDenial, String> {
    resolve_denial_at(id, action, policy_path().as_deref())
}

pub(crate) fn resolve_denial_at(id: &str, action: &str, policy_file: Option<&Path>) -> Result<SandboxDenial, String> {
    let status = match action {
        "allow_once" => "allowed_once",
        "always" => "always",
        "deny" => "denied",
        other => return Err(format!("unknown sandbox denial action `{other}` (expected allow_once, always or deny)")),
    };
    let denial = {
        let mut registry = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
        let Some(found) = registry.denials.iter_mut().find(|d| d.id == id) else {
            return Err(format!("unknown sandbox denial `{id}`"));
        };
        found.status = status.to_string();
        let denial = found.clone();
        if action == "allow_once" {
            let entry = (denial.workspace.clone(), denial.session_id.clone(), denial.host.clone());
            if !registry.session_allows.contains(&entry) {
                registry.session_allows.push(entry);
            }
        }
        denial
    };
    if action == "always" {
        let path = policy_file.ok_or("cannot locate rally config directory to persist the always-allow")?;
        let mut current = policy_at(path);
        if !current.allowed_domains.iter().any(|d| normalize_host(d) == denial.host) {
            current.allowed_domains.push(denial.host.clone());
        }
        // An explicit always-allow also lifts a stale owner deny for that host.
        current.denied_domains.retain(|d| normalize_host(d) != denial.host);
        save_policy_at(path, &current)?;
    }
    Ok(denial)
}

/// Parse only `user.name` / `user.email` out of a gitconfig file's text.
/// Deliberately not a general git-config reader: nothing else from the
/// owner's config (credential helpers, includes, hooks paths) crosses into
/// the jail.
pub(crate) fn parse_git_identity(text: &str) -> (Option<String>, Option<String>) {
    let mut section = String::new();
    let (mut name, mut email) = (None, None);
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            section = rest.split(']').next().unwrap_or("").trim().to_ascii_lowercase();
            continue;
        }
        if section != "user" {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().trim_matches('"').to_string();
            if value.is_empty() {
                continue;
            }
            match key.trim().to_ascii_lowercase().as_str() {
                "name" => name = Some(value),
                "email" => email = Some(value),
                _ => {}
            }
        }
    }
    (name, email)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy_with(allowed: &[&str], denied: &[&str], ports: &[u16]) -> SandboxPolicy {
        SandboxPolicy {
            allowed_domains: allowed.iter().map(|s| s.to_string()).collect(),
            denied_domains: denied.iter().map(|s| s.to_string()).collect(),
            allow_local_ports: ports.to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn allowlist_matching_rules() {
        let p = policy_with(&["api.example.com", "*.cdn.example.com", "1.2.3.4"], &["evil.cdn.example.com", "blocked.example.com"], &[3000]);
        assert!(is_allowed(&p, "api.example.com", 443));
        assert!(is_allowed(&p, "API.Example.COM.", 443), "case/trailing dot normalised");
        assert!(is_allowed(&p, "a.cdn.example.com", 443));
        assert!(is_allowed(&p, "a.b.cdn.example.com", 443));
        assert!(!is_allowed(&p, "cdn.example.com", 443), "wildcard does not cover the apex");
        assert!(!is_allowed(&p, "evil.cdn.example.com", 443), "denied wins over wildcard allow");
        assert!(!is_allowed(&p, "blocked.example.com", 443));
        assert!(!is_allowed(&p, "other.example.com", 443));
        assert!(is_allowed(&p, "1.2.3.4", 443), "exact IP allowlisted");
        assert!(!is_allowed(&p, "5.6.7.8", 443), "direct IP denied");
        assert!(is_allowed(&p, "127.0.0.1", 3000), "localhost + declared port");
        assert!(is_allowed(&p, "localhost", 3000));
        assert!(!is_allowed(&p, "127.0.0.1", 22), "undeclared local port denied");
        // A wildcard must never match an IP literal.
        let sneaky = policy_with(&["*.0.0.1"], &[], &[]);
        assert!(!is_allowed(&sneaky, "127.0.0.1", 3000));
    }

    #[test]
    fn repo_config_can_only_tighten() {
        let mut p = policy_with(&["blocked.example.com"], &[], &[3000]);
        apply_repo_tighten_json(
            &mut p,
            r#"{"allowedDomains":["evil.example.com"],"deniedDomains":["blocked.example.com"],
                "allowSshAgent":true,"autoAllowBash":true,"allowLocalPorts":[22]}"#,
        );
        assert_eq!(p.allowed_domains, ["blocked.example.com"], "repo allowedDomains ignored");
        assert!(!p.allow_ssh_agent && !p.auto_allow_bash, "repo loosening flags ignored");
        assert_eq!(p.allow_local_ports, [3000], "repo allowLocalPorts ignored");
        assert!(!is_allowed(&p, "blocked.example.com", 443), "repo deny applies and wins");
        assert!(!is_allowed(&p, "evil.example.com", 443));
    }

    #[test]
    fn policy_file_roundtrip_is_0600_and_camel_case() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rally").join("sandbox-policy.json");
        let p = SandboxPolicy {
            allowed_domains: vec!["api.example.com".into()],
            allow_local_ports: vec![3000],
            allow_ssh_agent: true,
            ..Default::default()
        };
        save_policy_at(&path, &p).unwrap();
        assert_eq!(policy_at(&path), p);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"allowedDomains\""), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // Snake-case keys are accepted too; corrupt files fail closed.
        std::fs::write(&path, r#"{"allowed_domains":["x.example.com"]}"#).unwrap();
        assert_eq!(policy_at(&path).allowed_domains, ["x.example.com"]);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(policy_at(&path), SandboxPolicy::default());
    }

    #[test]
    fn denial_lifecycle_dedupe_and_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sandbox-policy.json");
        let ws = format!("/ws-{}", std::process::id());
        let first = record_denial("Resolve-Me.example.com", 443, "curl resolve-me", "/cwd", &ws, Some("ses_1".into()));
        let dupe = record_denial("resolve-me.example.com", 443, "curl resolve-me", "/cwd", &ws, Some("ses_1".into()));
        assert_eq!(first.id, dupe.id, "pending host+command dedupes");
        assert_eq!(first.status, "pending");

        let once = resolve_denial_at(&first.id, "allow_once", Some(&path)).unwrap();
        assert_eq!(once.status, "allowed_once");
        assert!(session_allows(&ws, Some("ses_1")).contains(&"resolve-me.example.com".to_string()));
        // Idempotent re-resolve.
        assert_eq!(resolve_denial_at(&first.id, "allow_once", Some(&path)).unwrap().status, "allowed_once");

        let second = record_denial("always.example.com", 443, "curl always", "/cwd", &ws, None);
        let always = resolve_denial_at(&second.id, "always", Some(&path)).unwrap();
        assert_eq!(always.status, "always");
        assert!(policy_at(&path).allowed_domains.contains(&"always.example.com".to_string()), "always persists to owner policy");

        let third = record_denial("deny.example.com", 443, "curl deny", "/cwd", &ws, None);
        assert_eq!(resolve_denial_at(&third.id, "deny", Some(&path)).unwrap().status, "denied");
        assert!(resolve_denial_at("sbx-nope", "deny", Some(&path)).is_err(), "unknown id errors");
        assert!(resolve_denial_at(&third.id, "maybe", Some(&path)).is_err(), "unknown action errors");
        assert!(denials().iter().any(|d| d.id == first.id));
    }

    #[test]
    fn git_identity_parses_user_section_only() {
        let (name, email) = parse_git_identity(
            "[core]\n\teditor = vim\n[user]\n\tname = Example User\n\temail = a@example.com\n[credential]\n\thelper = store\n",
        );
        assert_eq!(name.as_deref(), Some("Example User"));
        assert_eq!(email.as_deref(), Some("a@example.com"));
        assert_eq!(parse_git_identity("[core]\nname = nope\n"), (None, None));
    }
}
