//! `/api/rally/sandbox`: bubblewrap availability plus the owner's network policy.
//! Working Rally functions are always on by default and there is no feature-toggle
//! endpoint or Settings page; opting out (or explicitly enabling the sandbox for
//! fail-closed behaviour) is advanced config only (`features.<key>` / `RALLY_FLAGS`).
//!
//! The owner config file is read only to report the effective sandbox state; this
//! module never writes activation settings. Availability is the shell sandbox's cached
//! self-test (`rally_tools::shell::sandbox`): where bubblewrap is unavailable, the
//! default-on sandbox falls back unsandboxed with a loud warning (reported in `detail`),
//! while an explicit `features.sandbox: true` stays fail-closed and refuses.
//!
//! The network policy (allowed/denied domains, localhost ports, SSH-agent and auto-allow
//! switches) and refused-host denials live in the engine's sandbox store; this module
//! validates what the owner sends before anything is persisted and maps engine records
//! onto the wire types. A validation failure persists nothing.

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use rally_server::rally_api::{SandboxDenial, SandboxUpdateRequest};
use rally_server::{ApiError, SandboxStatus};
use rally_tools::shell::sandbox as engine;

/// Rally's own writable config file name (`rally_config::discovery::WRITE_NAME`).
const FILE: &str = "rally.json";

fn failed(message: impl Into<String>) -> ApiError {
    ApiError::Typed {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        body: serde_json::json!({ "_tag": "SandboxFailed", "message": message.into() }),
    }
}

/// A value the owner sent that policy cannot hold: typed `400`, nothing persisted.
fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::Typed {
        status: StatusCode::BAD_REQUEST,
        body: serde_json::json!({ "_tag": "SandboxInvalid", "message": message.into() }),
    }
}

/// One policy domain, normalized (trimmed, lowercased, root dot dropped): an exact host
/// (`api.example.com`, or an IPv4 address) or a wildcard (`*.example.com`). Schemes, ports,
/// paths, bare `*`, single labels and label garbage are refused — a pattern that can never
/// match a CONNECT host must fail here, in front of the owner, not silently in the proxy.
fn validate_domain(field: &str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim().to_ascii_lowercase();
    let reject = |why: &str| {
        invalid(format!(
            "{field}: {raw:?} is not a valid domain ({why}); use an exact host like \"api.example.com\" or a wildcard like \"*.example.com\", with no scheme, port or path"
        ))
    };
    if value.is_empty() {
        return Err(reject("empty"));
    }
    if value.contains("://") || value.contains('/') || value.contains(':') || value.chars().any(char::is_whitespace) {
        return Err(reject("scheme, port, path or whitespace"));
    }
    let (wildcard, host) = match value.strip_prefix("*.") {
        Some(rest) => (true, rest),
        None => (false, value.as_str()),
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.contains('*') {
        return Err(reject("`*` is only allowed as the leading \"*.\""));
    }
    if host.len() > 253 {
        return Err(reject("longer than 253 characters"));
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return Err(reject("a single label is not a domain"));
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return Err(reject("empty or over-long label"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(reject("a label may not start or end with `-`"));
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(reject("labels hold only letters, digits and `-` (punycode for IDN)"));
        }
    }
    // An all-numeric tail is an IPv4 address or garbage, never a domain.
    if labels.last().is_some_and(|last| last.chars().all(|c| c.is_ascii_digit())) {
        let ipv4 = labels.len() == 4 && labels.iter().all(|label| label.parse::<u8>().is_ok());
        if !ipv4 {
            return Err(reject("numeric tail is not a valid IPv4 address"));
        }
        if wildcard {
            return Err(reject("an IP address cannot be wildcarded"));
        }
    }
    Ok(if wildcard { format!("*.{host}") } else { host.to_string() })
}

/// A domain list, each entry validated and normalized, duplicates dropped in first-seen order.
fn validate_domains(field: &str, raw: &[String]) -> Result<Vec<String>, ApiError> {
    let mut domains: Vec<String> = Vec::with_capacity(raw.len());
    for entry in raw {
        let domain = validate_domain(field, entry)?;
        if !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    Ok(domains)
}

/// Localhost ports the jail may reach: `1..=65535`, duplicates dropped in first-seen order.
fn validate_ports(raw: &[u32]) -> Result<Vec<u16>, ApiError> {
    let mut ports: Vec<u16> = Vec::with_capacity(raw.len());
    for &port in raw {
        if !(1..=65535).contains(&port) {
            return Err(invalid(format!("allowLocalPorts: {port} is not a port (use 1-65535)")));
        }
        let port = port as u16;
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    Ok(ports)
}

/// Overlay the policy fields a request carries onto the stored policy, validating each one.
/// Pure apart from the values passed in, so the roundtrip is testable without the store.
fn apply_policy_update(mut policy: engine::SandboxPolicy, request: &SandboxUpdateRequest) -> Result<engine::SandboxPolicy, ApiError> {
    if let Some(domains) = &request.allowed_domains {
        policy.allowed_domains = validate_domains("allowedDomains", domains)?;
    }
    if let Some(domains) = &request.denied_domains {
        policy.denied_domains = validate_domains("deniedDomains", domains)?;
    }
    if let Some(ports) = &request.allow_local_ports {
        policy.allow_local_ports = validate_ports(ports)?;
    }
    if let Some(allow) = request.allow_ssh_agent {
        policy.allow_ssh_agent = allow;
    }
    if let Some(auto) = request.auto_allow_bash {
        policy.auto_allow_bash = auto;
    }
    Ok(policy)
}

/// Whether a request carries any policy field (and so needs the store written).
fn policy_requested(request: &SandboxUpdateRequest) -> bool {
    request.allowed_domains.is_some()
        || request.denied_domains.is_some()
        || request.allow_local_ports.is_some()
        || request.allow_ssh_agent.is_some()
        || request.auto_allow_bash.is_some()
}

/// The config directory the owner's `rally.json` lives in.
pub fn config_dir() -> PathBuf {
    rally_util::Global::resolve().config
}

/// The owner's `rally.json` parsed as JSONC; `None` when absent or empty. A file that
/// cannot be parsed is an honest error, never a silent default that would let a later
/// write clobber it.
fn read_owner_value(dir: &Path) -> Result<Option<serde_json::Value>, ApiError> {
    let path = dir.join(FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(format!("Could not read {}: {e}", path.display()))),
    };
    if text.trim().is_empty() {
        return Ok(None);
    }
    let (value, errors) = rally_config::jsonc_edit::parse(&text, rally_config::jsonc_edit::ParseOptions::default());
    match value {
        Some(value) if errors.is_empty() => Ok(Some(value)),
        _ => Err(failed(format!(
            "{} is not valid JSON/JSONC; fix it by hand — the feature setting was not changed",
            path.display()
        ))),
    }
}

/// The owner document as one config entry (normalized, so `features` and legacy
/// `experimental` both fold), or no entries when the file is absent.
fn owner_entries(dir: &Path) -> Result<Vec<rally_config::Entry>, ApiError> {
    let Some(value) = read_owner_value(dir)? else { return Ok(Vec::new()) };
    let encoded = rally_config::normalize(&value).encoded().cloned().unwrap_or(serde_json::Value::Object(Default::default()));
    let info = rally_config::Info::from_value(&encoded).unwrap_or_default();
    Ok(vec![rally_config::Entry::Document { path: Some(dir.join(FILE)), info, integration: None, wellknown: None }])
}

/// Effective sandbox state for the owner file: `(enabled, source)`. Default-on.
fn sandbox_state(dir: &Path) -> Result<(bool, String), ApiError> {
    sandbox_state_with(dir, rally_util::variable::env_var("FLAGS").as_deref())
}

fn sandbox_state_with(dir: &Path, overrides: Option<&str>) -> Result<(bool, String), ApiError> {
    let entries = owner_entries(dir)?;
    let state = rally_config::flag::resolve(&entries, rally_util::version::CHANNEL, overrides)["sandbox"];
    Ok((state.enabled, state.source.as_str().to_string()))
}

fn status(dir: &Path) -> Result<SandboxStatus, ApiError> {
    let (enabled, source) = sandbox_state(dir)?;
    let (bwrap_available, detail) = rally_tools::shell::sandbox::availability_detail();
    let mut detail = if enabled && !bwrap_available {
        if source == "default" {
            format!(
                "Sandbox is always on by default but bubblewrap is unavailable, so shell commands run UNSANDBOXED with a warning. Install bubblewrap for the jail. {detail}"
            )
        } else {
            format!("Sandbox is explicitly enabled but bubblewrap is unavailable, so shell commands will refuse to run unsandboxed. {detail}")
        }
    } else if !enabled {
        format!("Sandbox is off (explicit opt-out); shell commands run unsandboxed. {detail}")
    } else if source == "default" {
        format!("Sandbox is on by default. {detail}")
    } else {
        detail
    };
    if dir.join("rally.jsonc").is_file() {
        // rally.jsonc outranks rally.json in the load order, so a features.sandbox there
        // would shadow the value this endpoint reads and writes. Say so instead of lying.
        detail = format!(
            "{detail} Note: rally.jsonc also exists and outranks rally.json; an advanced-config sandbox setting there takes precedence."
        );
    }
    let policy = engine::policy();
    Ok(SandboxStatus {
        enabled,
        source,
        bwrap_available,
        detail,
        allowed_domains: policy.allowed_domains,
        denied_domains: policy.denied_domains,
        allow_local_ports: policy.allow_local_ports,
        allow_ssh_agent: policy.allow_ssh_agent,
        auto_allow_bash: policy.auto_allow_bash,
        landlock_available: engine::landlock_available(),
    })
}

/// `GET /api/rally/sandbox`.
pub fn get(dir: &Path) -> Result<SandboxStatus, ApiError> {
    status(dir)
}

/// `POST /api/rally/sandbox`: persist only the policy fields present, then answer the
/// resulting status. Activation is not accepted here: working functions stay on by
/// default and opting out is advanced config only. Validation runs before any write.
pub fn update(dir: &Path, request: &SandboxUpdateRequest) -> Result<SandboxStatus, ApiError> {
    if policy_requested(request) {
        let policy = apply_policy_update(engine::policy(), request)?;
        engine::save_policy(&policy).map_err(|e| failed(format!("Could not save the sandbox policy: {e}")))?;
    }
    status(dir)
}

/// Engine denial → wire denial. `session_id`/`workspace` ride along verbatim: they name the
/// one sandbox instance (agent session + worktree) the refusal belongs to, which is the scope
/// any approval of it is confined to.
fn wire_denial(denial: engine::SandboxDenial) -> SandboxDenial {
    SandboxDenial {
        id: denial.id,
        host: denial.host,
        port: denial.port,
        command: denial.command,
        cwd: denial.cwd,
        workspace: denial.workspace,
        session_id: denial.session_id,
        created_at: denial.created_at_ms,
        status: denial.status,
    }
}

/// `GET /api/rally/sandbox/denials`: every recorded refusal, each scoped to its own
/// session/workspace (see [`wire_denial`]).
pub fn denials() -> Result<Vec<SandboxDenial>, ApiError> {
    Ok(engine::denials().into_iter().map(wire_denial).collect())
}

/// The decisions an owner can record on a denial.
pub const DENIAL_ACTIONS: [&str; 3] = ["allow_once", "always", "deny"];

/// `POST /api/rally/sandbox/denials/{id}` (decision half; the retry lives with the shell
/// service in `backend.rs`). The approval is scoped by the recorded denial alone — its
/// session and host — and this function accepts nothing that could re-scope or widen it:
/// a parent session resolving a child's denial grants that child session that one host,
/// never a broader jail for anyone. Unknown action is a typed `400`, unknown id a typed
/// `404`; an engine refusal after both checks (e.g. already resolved) is a `500` carrying
/// the engine's reason verbatim.
pub fn resolve(id: &str, action: &str) -> Result<SandboxDenial, ApiError> {
    if !DENIAL_ACTIONS.contains(&action) {
        return Err(invalid(format!(
            "action: {action:?} is not a sandbox decision (use \"allow_once\", \"always\" or \"deny\")"
        )));
    }
    if !engine::denials().iter().any(|denial| denial.id == id) {
        return Err(ApiError::Typed {
            status: StatusCode::NOT_FOUND,
            body: serde_json::json!({ "_tag": "SandboxDenialNotFound", "message": format!("No sandbox denial with id {id:?}") }),
        });
    }
    engine::resolve_denial(id, action).map(wire_denial).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_file_and_key_read_as_default_on() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(sandbox_state_with(dir.path(), None).unwrap(), (true, "default".to_string()));
        std::fs::write(dir.path().join(FILE), r#"{"model":"x/y"}"#).unwrap();
        assert_eq!(sandbox_state_with(dir.path(), None).unwrap(), (true, "default".to_string()));
        std::fs::write(dir.path().join(FILE), r#"{"experimental":{"todo":true}}"#).unwrap();
        assert_eq!(sandbox_state_with(dir.path(), None).unwrap(), (true, "default".to_string()));
        // Legacy explicit opt-in and opt-out still read, below features.
        std::fs::write(dir.path().join(FILE), r#"{"experimental":{"sandbox":true}}"#).unwrap();
        assert_eq!(sandbox_state_with(dir.path(), None).unwrap(), (true, "config".to_string()));
        std::fs::write(dir.path().join(FILE), r#"{"experimental":{"sandbox":true},"features":{"sandbox":false}}"#).unwrap();
        assert_eq!(sandbox_state_with(dir.path(), None).unwrap(), (false, "config".to_string()));
        // Env wins and says so.
        assert_eq!(sandbox_state_with(dir.path(), Some("sandbox")).unwrap(), (true, "env".to_string()));
    }

    #[test]
    fn domains_normalize_and_garbage_is_refused() {
        for (raw, want) in [
            ("api.example.com", "api.example.com"),
            ("  API.Example.COM. ", "api.example.com"),
            ("*.example.com", "*.example.com"),
            ("*.API.example.co.uk", "*.api.example.co.uk"),
            ("xn--nxasmqxa.example", "xn--nxasmqxa.example"),
            ("203.0.113.7", "203.0.113.7"),
        ] {
            assert_eq!(validate_domain("allowedDomains", raw).unwrap(), want, "{raw}");
        }
        for raw in [
            "",
            "   ",
            "https://api.example.com",
            "api.example.com:443",
            "api.example.com/path",
            "api example.com",
            "*",
            "*.*.example.com",
            "api.*.example.com",
            "*.com",
            "localhost",
            "-api.example.com",
            "api-.example.com",
            "api..example.com",
            ".api.example.com",
            "api_example.com",
            "999.0.113.7",
            "1.2.3.4.5",
            "*.203.0.113.7",
        ] {
            assert!(validate_domain("allowedDomains", raw).is_err(), "{raw:?} must be refused");
        }
        // Duplicates collapse after normalization, first-seen order kept.
        let domains = validate_domains("allowedDomains", &["B.example.com".into(), "a.example.com".into(), "b.example.com".into()]).unwrap();
        assert_eq!(domains, ["b.example.com", "a.example.com"]);
    }

    #[test]
    fn ports_are_bounded_and_deduped() {
        assert_eq!(validate_ports(&[3000, 5173, 3000]).unwrap(), [3000, 5173]);
        assert_eq!(validate_ports(&[1, 65535]).unwrap(), [1, 65535]);
        for raw in [&[0][..], &[65536][..], &[3000, 70000][..]] {
            assert!(validate_ports(raw).is_err(), "{raw:?} must be refused");
        }
    }

    #[test]
    fn policy_update_overlays_only_present_fields() {
        let stored = engine::SandboxPolicy {
            allowed_domains: vec!["old.example.com".into()],
            denied_domains: vec!["bad.example.com".into()],
            allow_local_ports: vec![3000],
            allow_ssh_agent: false,
            auto_allow_bash: false,
        };
        let request = SandboxUpdateRequest {
            allowed_domains: Some(vec!["*.Example.com".into(), "api.example.com".into()]),
            allow_local_ports: Some(vec![5173]),
            auto_allow_bash: Some(true),
            ..Default::default()
        };
        let policy = apply_policy_update(stored, &request).unwrap();
        assert_eq!(policy.allowed_domains, ["*.example.com", "api.example.com"]);
        assert_eq!(policy.denied_domains, ["bad.example.com"], "absent field keeps the stored value");
        assert_eq!(policy.allow_local_ports, [5173]);
        assert!(!policy.allow_ssh_agent);
        assert!(policy.auto_allow_bash);
        assert!(policy_requested(&request));
        assert!(!policy_requested(&SandboxUpdateRequest::default()));
    }

    #[test]
    fn invalid_policy_persists_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let request = SandboxUpdateRequest {
            allowed_domains: Some(vec!["https://api.example.com".into()]),
            ..Default::default()
        };
        assert!(update(dir.path(), &request).is_err());
        assert_eq!(sandbox_state_with(dir.path(), None).unwrap(), (true, "default".to_string()), "validation failure must not change activation");
        assert!(!dir.path().join(FILE).exists());
    }

    #[test]
    fn resolve_refuses_bad_actions_before_touching_the_store() {
        for action in ["", "allow", "ALLOW_ONCE", "always_allow"] {
            assert!(resolve("no-such-id", action).is_err(), "{action:?}");
        }
    }
}
