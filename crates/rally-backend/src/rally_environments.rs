//! `/api/rally/environments`: Local plus the saved machine table.
//!
//! The table is `machines.json` in rally's config directory — the same file
//! (and directory, [`rally_util::Global::resolve`]'s `config`) the TUI's
//! environment switch reads through `rally-connect::machines`. This crate
//! cannot depend on `rally-connect` (it depends on `rally-backend` for the
//! relay responder, so that would be a cycle), so the file format is mirrored
//! here: `{ "machines": [{name, ssh?|url?, password?}] }`. Unknown fields —
//! top-level and per-machine — are preserved across a rewrite.
//!
//! Relay devices are *not* listed: presence comes from the Connect relay,
//! which only `rally-connect` can ask. A saved entry with neither `ssh` nor
//! `url` (a relay-join placeholder) still lists, as kind `relay`, status
//! `unknown`. Passwords are write-only: stored in the file (0600 on Unix),
//! never returned by any endpoint.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use rally_server::{
    ApiError, EnvironmentCreateOutcome, EnvironmentCreateRequest, EnvironmentInfo, EnvironmentKind,
    EnvironmentStatus, EnvironmentTest,
};
use serde::{Deserialize, Serialize};

/// Same file name as `rally_connect::machines::FILE`.
const FILE: &str = "machines.json";
/// How long a URL environment probe may take before it is reported offline.
const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// One `machines.json` row (mirror of `rally_connect::machines::Machine`,
/// plus unknown-field preservation).
#[derive(Clone, Default, Serialize, Deserialize)]
struct Machine {
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<String>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

// A password must never reach a log line through Debug.
impl std::fmt::Debug for Machine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Machine")
            .field("name", &self.name)
            .field("ssh", &self.ssh)
            .field("url", &self.url)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Machines {
    #[serde(default)]
    machines: Vec<Machine>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

fn failed(message: impl Into<String>) -> ApiError {
    ApiError::Typed {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        body: serde_json::json!({ "_tag": "EnvironmentFailed", "message": message.into() }),
    }
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::invalid_request(message)
}

/// The config directory the TUI/binary read `machines.json` from.
pub fn config_dir() -> PathBuf {
    rally_util::Global::resolve().config
}

fn load(dir: &Path) -> Result<Machines, ApiError> {
    let path = dir.join(FILE);
    if !path.exists() {
        return Ok(Machines::default());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| failed(format!("Could not read {}: {e}", path.display())))?;
    serde_json::from_str(&text).map_err(|e| {
        failed(format!(
            "{} is not valid JSON ({e}); fix or remove it — environments were not changed",
            path.display()
        ))
    })
}

/// Write the table back atomically (temp file + rename), owner-only on Unix
/// because it can hold passwords.
fn save(dir: &Path, machines: &Machines) -> Result<(), ApiError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| failed(format!("Could not create {}: {e}", dir.display())))?;
    let path = dir.join(FILE);
    let tmp = dir.join(format!(".{FILE}.tmp-{}", std::process::id()));
    let text = serde_json::to_string_pretty(machines)
        .map_err(|e| failed(format!("Could not encode environments: {e}")))?;
    std::fs::write(&tmp, format!("{text}\n"))
        .map_err(|e| failed(format!("Could not write {}: {e}", tmp.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        failed(format!("Could not write {}: {e}", path.display()))
    })
}

fn trimmed(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}

/// Validate a create request into a storable row. The server is the
/// authority; the GUI mirrors these rules only to flag fields early.
fn validate(request: &EnvironmentCreateRequest) -> Result<Machine, ApiError> {
    let name = request.name.trim().to_string();
    if name.is_empty() {
        return Err(invalid("Environment name is required."));
    }
    if name.chars().count() > 100 {
        return Err(invalid("Environment name must be at most 100 characters."));
    }
    if name.eq_ignore_ascii_case("local") {
        return Err(invalid("“Local” is reserved for this computer; choose another name."));
    }
    if name.chars().any(|c| c.is_control() || c == '/' || c == '\\') {
        return Err(invalid("Environment name must not contain slashes or control characters."));
    }
    let ssh = trimmed(&request.ssh);
    let url = trimmed(&request.url);
    let password = trimmed(&request.password);
    let machine = match (ssh, url) {
        (Some(_), Some(_)) => {
            return Err(invalid("Give either an SSH host or a server URL, not both."));
        }
        (None, None) => {
            return Err(invalid("Give an SSH host or a server URL for this environment."));
        }
        (Some(ssh), None) => {
            if password.is_some() {
                return Err(invalid("A password only applies to a server URL, not an SSH host."));
            }
            // The host is later handed to ssh: no option injection, no spaces.
            if ssh.starts_with('-')
                || !ssh.chars().all(|c| c.is_ascii_alphanumeric() || "._@:-[]".contains(c))
            {
                return Err(invalid(format!(
                    "SSH host “{ssh}” is not a valid host or ~/.ssh/config alias."
                )));
            }
            Machine { name, ssh: Some(ssh), url: None, password: None, extra: Default::default() }
        }
        (None, Some(url)) => {
            let parsed = reqwest::Url::parse(&url)
                .map_err(|_| invalid(format!("Server URL “{url}” is not a valid URL.")))?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err(invalid("Server URL must start with http:// or https://."));
            }
            if parsed.host_str().is_none() {
                return Err(invalid("Server URL must include a host, e.g. http://10.0.0.4:4096."));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(invalid(
                    "Put the password in the password field, not inside the server URL.",
                ));
            }
            let url = url.trim_end_matches('/').to_string();
            Machine { name, ssh: None, url: Some(url), password, extra: Default::default() }
        }
    };
    Ok(machine)
}

/// The wire row for a saved machine, before any URL probe refines `status`.
fn info(machine: &Machine) -> EnvironmentInfo {
    let (kind, status, detail) = match (&machine.url, &machine.ssh) {
        (Some(url), _) => (EnvironmentKind::Url, EnvironmentStatus::Available, Some(url.clone())),
        (None, Some(ssh)) => (
            EnvironmentKind::Ssh,
            EnvironmentStatus::Unknown,
            Some(format!("ssh {ssh} — not tested")),
        ),
        (None, None) => (
            EnvironmentKind::Relay,
            EnvironmentStatus::Unknown,
            Some("Relay device — no SSH host or URL configured".to_string()),
        ),
    };
    EnvironmentInfo {
        id: machine.name.clone(),
        name: machine.name.clone(),
        kind,
        status,
        detail,
        url: machine.url.clone(),
        ssh: machine.ssh.clone(),
        harnesses: Vec::new(),
    }
}

fn local() -> EnvironmentInfo {
    EnvironmentInfo {
        id: "local".to_string(),
        name: "Local".to_string(),
        kind: EnvironmentKind::Local,
        status: EnvironmentStatus::Connected,
        detail: Some("This computer".to_string()),
        url: None,
        ssh: None,
        harnesses: Vec::new(),
    }
}

/// Probe a rally server URL: `GET /api/info`, falling back to `/api/health`
/// when the first answers an HTTP error. Any 2xx is reachable; the message
/// says exactly what happened otherwise.
async fn probe(url: &str, password: Option<&str>) -> EnvironmentTest {
    let client = match reqwest::Client::builder().timeout(PROBE_TIMEOUT).build() {
        Ok(client) => client,
        Err(e) => {
            return EnvironmentTest {
                ok: false,
                tested: false,
                message: format!("Could not run the connection test: {e}"),
            };
        }
    };
    let base = url.trim_end_matches('/');
    let mut last = String::new();
    for path in ["/api/info", "/api/health"] {
        let mut request = client.get(format!("{base}{path}"));
        if let Some(password) = password {
            // rally serve basic-auth user is `opencode` (see lib/api.ts).
            request = request.basic_auth("opencode", Some(password));
        }
        match request.send().await {
            Ok(response) if response.status().is_success() => {
                return EnvironmentTest {
                    ok: true,
                    tested: true,
                    message: format!("Reached {base} — rally answered {path}."),
                };
            }
            Ok(response) => {
                let status = response.status();
                last = if status == reqwest::StatusCode::UNAUTHORIZED {
                    format!("Reached {base}, but it rejected the password (401).")
                } else {
                    format!("Reached {base}, but {path} answered {status}.")
                };
            }
            Err(e) => {
                // A transport failure on /api/info will fail /api/health the
                // same way; report it once instead of doubling the wait.
                let reason = if e.is_timeout() {
                    format!("timed out after {}s", PROBE_TIMEOUT.as_secs_f32())
                } else if e.is_connect() {
                    "connection refused or host unreachable".to_string()
                } else {
                    e.to_string()
                };
                return EnvironmentTest {
                    ok: false,
                    tested: true,
                    message: format!("Could not reach {base}: {reason}."),
                };
            }
        }
    }
    EnvironmentTest { ok: false, tested: true, message: last }
}

/// `GET /api/rally/environments`: Local first, then saved entries in file
/// order. URL entries are probed (in parallel, short timeout) so `status`
/// is measured, not assumed; SSH/relay entries stay `unknown`.
pub async fn list(dir: &Path) -> Result<Vec<EnvironmentInfo>, ApiError> {
    let machines = load(dir)?;
    let probes = machines.machines.iter().map(|machine| async move {
        let mut row = info(machine);
        if let Some(url) = &machine.url {
            let test = probe(url, machine.password.as_deref()).await;
            row.status = if test.ok {
                EnvironmentStatus::Connected
            } else {
                EnvironmentStatus::Offline
            };
            if !test.ok {
                row.detail = Some(test.message);
            }
        }
        row
    });
    let mut environments = vec![local()];
    environments.extend(futures::future::join_all(probes).await);
    Ok(environments)
}

/// `POST /api/rally/environments`: validate, upsert by name
/// (case-insensitive, like the TUI's table), save, then test honestly —
/// a URL is probed, SSH is reported as not tested rather than shelled out to.
pub async fn create(
    dir: &Path,
    request: EnvironmentCreateRequest,
) -> Result<EnvironmentCreateOutcome, ApiError> {
    let machine = validate(&request)?;
    let mut machines = load(dir)?;
    let created = match machines
        .machines
        .iter_mut()
        .find(|m| m.name.eq_ignore_ascii_case(&machine.name))
    {
        Some(slot) => {
            // Keep unknown fields the old row carried.
            let mut machine = machine;
            machine.extra = std::mem::take(&mut slot.extra);
            *slot = machine;
            false
        }
        None => {
            machines.machines.push(machine);
            true
        }
    };
    save(dir, &machines)?;
    let saved = machines
        .machines
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(request.name.trim()))
        .expect("just upserted");
    let mut environment = info(saved);
    let test = match &saved.url {
        Some(url) => {
            let test = probe(url, saved.password.as_deref()).await;
            environment.status = if test.ok {
                EnvironmentStatus::Connected
            } else {
                EnvironmentStatus::Offline
            };
            test
        }
        None => EnvironmentTest {
            ok: false,
            tested: false,
            message: "Not tested — SSH environments are checked when you connect to them."
                .to_string(),
        },
    };
    Ok(EnvironmentCreateOutcome { environment, test, created })
}

/// `DELETE /api/rally/environments/{name}`: remove a saved entry.
/// Local is `400`; a name that is not saved (e.g. a relay device, which
/// this server cannot enumerate) is `404` with that explanation.
pub fn delete(dir: &Path, name: &str) -> Result<(), ApiError> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("local") {
        return Err(invalid("Local is this computer and cannot be removed."));
    }
    let mut machines = load(dir)?;
    let before = machines.machines.len();
    machines.machines.retain(|m| !m.name.eq_ignore_ascii_case(name));
    if machines.machines.len() == before {
        return Err(ApiError::Typed {
            status: StatusCode::NOT_FOUND,
            body: serde_json::json!({
                "_tag": "EnvironmentNotFound",
                "message": format!(
                    "No saved environment named “{name}”. Relay devices are managed by Connect and cannot be removed here."
                ),
            }),
        });
    }
    save(dir, &machines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: &str, ssh: Option<&str>, url: Option<&str>) -> EnvironmentCreateRequest {
        EnvironmentCreateRequest {
            name: name.into(),
            ssh: ssh.map(str::to_string),
            url: url.map(str::to_string),
            password: None,
        }
    }

    fn status_of(result: Result<Machine, ApiError>) -> StatusCode {
        result.unwrap_err().status()
    }

    #[test]
    fn validation_requires_a_name_and_exactly_one_address() {
        assert_eq!(status_of(validate(&request("  ", Some("laptop"), None))), StatusCode::BAD_REQUEST);
        assert_eq!(status_of(validate(&request("box", None, None))), StatusCode::BAD_REQUEST);
        assert_eq!(
            status_of(validate(&request("box", Some("laptop"), Some("http://x:1")))),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(status_of(validate(&request("Local", Some("laptop"), None))), StatusCode::BAD_REQUEST);
        assert_eq!(status_of(validate(&request("a/b", Some("laptop"), None))), StatusCode::BAD_REQUEST);
        assert!(validate(&request("box", Some("user@laptop"), None)).is_ok());
    }

    #[test]
    fn validation_rejects_bad_ssh_and_url_values() {
        // Option injection / spaces never reach an ssh invocation.
        assert_eq!(status_of(validate(&request("box", Some("-oProxyCommand=x"), None))), StatusCode::BAD_REQUEST);
        assert_eq!(status_of(validate(&request("box", Some("two words"), None))), StatusCode::BAD_REQUEST);
        assert_eq!(status_of(validate(&request("box", None, Some("not a url")))), StatusCode::BAD_REQUEST);
        assert_eq!(status_of(validate(&request("box", None, Some("ftp://x:1")))), StatusCode::BAD_REQUEST);
        assert_eq!(
            status_of(validate(&request("box", None, Some("http://user:secret@x:4096")))),
            StatusCode::BAD_REQUEST
        );
        let mut with_password = request("box", Some("laptop"), None);
        with_password.password = Some("secret".into());
        assert_eq!(status_of(validate(&with_password)), StatusCode::BAD_REQUEST);
        // Trailing slash is normalised so probes and detail agree.
        let machine = validate(&request("box", None, Some("http://10.0.0.4:4096/"))).unwrap();
        assert_eq!(machine.url.as_deref(), Some("http://10.0.0.4:4096"));
    }

    #[tokio::test]
    async fn create_upserts_and_delete_removes_without_leaking_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let mut create_request = request("scraper", None, Some("http://127.0.0.1:1"));
        create_request.password = Some("hunter2".into());
        let outcome = create(dir.path(), create_request).await.unwrap();
        assert!(outcome.created);
        // Port 1 refuses fast: the test is honest, the entry is still saved.
        assert!(outcome.test.tested && !outcome.test.ok, "{:?}", outcome.test);
        assert_eq!(outcome.environment.status, EnvironmentStatus::Offline);
        let wire = serde_json::to_string(&outcome).unwrap();
        assert!(!wire.contains("hunter2"), "{wire}");
        assert!(!wire.contains("password"), "{wire}");

        // Upsert by case-insensitive name replaces instead of duplicating.
        let outcome = create(dir.path(), request("SCRAPER", Some("scraper-host"), None))
            .await
            .unwrap();
        assert!(!outcome.created);
        assert!(!outcome.test.tested, "ssh is not tested: {:?}", outcome.test);
        let saved = load(dir.path()).unwrap();
        assert_eq!(saved.machines.len(), 1);
        assert_eq!(saved.machines[0].ssh.as_deref(), Some("scraper-host"));
        assert!(saved.machines[0].password.is_none());

        // Local and unknown names are typed errors; a saved name deletes.
        assert_eq!(delete(dir.path(), "local").unwrap_err().status(), StatusCode::BAD_REQUEST);
        assert_eq!(delete(dir.path(), "ghost").unwrap_err().status(), StatusCode::NOT_FOUND);
        delete(dir.path(), "scraper").unwrap();
        assert!(load(dir.path()).unwrap().machines.is_empty());
    }

    #[tokio::test]
    async fn list_puts_local_first_and_marks_unprobed_kinds_unknown() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            r#"{"machines":[
                {"name":"laptop","ssh":"laptop"},
                {"name":"idle"},
                {"name":"down","url":"http://127.0.0.1:1","password":"hunter2"}
            ],"futureTopLevel":true}"#,
        )
        .unwrap();
        let environments = list(dir.path()).await.unwrap();
        let summary: Vec<(&str, EnvironmentKind, EnvironmentStatus)> = environments
            .iter()
            .map(|e| (e.name.as_str(), e.kind, e.status))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("Local", EnvironmentKind::Local, EnvironmentStatus::Connected),
                ("laptop", EnvironmentKind::Ssh, EnvironmentStatus::Unknown),
                ("idle", EnvironmentKind::Relay, EnvironmentStatus::Unknown),
                ("down", EnvironmentKind::Url, EnvironmentStatus::Offline),
            ]
        );
        let wire = serde_json::to_string(&environments).unwrap();
        assert!(!wire.contains("hunter2"), "{wire}");

        // A rewrite preserves fields this build does not know about.
        create(dir.path(), request("newbox", Some("newbox"), None)).await.unwrap();
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(text.contains("futureTopLevel"), "{text}");
    }

    #[test]
    fn serialization_omits_absent_fields() {
        let wire = serde_json::to_value(local()).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "id": "local", "name": "Local", "kind": "local",
                "status": "connected", "detail": "This computer"
            })
        );
    }
}
