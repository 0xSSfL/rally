//! `/api/rally/local-presets`: user-authored presets for discovered local
//! models (LM Studio, Ollama, vLLM — the three servers Rally already
//! discovers in `rally_core::local_providers`).
//!
//! A preset names one local model plus the owner's chosen settings
//! (reasoning effort variant, temperature, context size, and a normal
//! user-authored system/task template). Presets live in their own
//! `local-presets.json` beside the owner's `rally.json` — user-editable,
//! never mixed into the config schema, written by atomic rename.
//!
//! Hard rules, enforced here rather than trusted to the client:
//! - `providerId` must be one of the three local discovery providers. A
//!   preset can never name a cloud or paid provider, so applying one can
//!   never fall back or route to paid inference.
//! - The latency probe only talks to loopback / private-network /
//!   link-local endpoints (the configured `baseURL` for that provider, or
//!   its default local origin). A public host is refused, not probed.
//! - Capability honesty is the client's job (it reads the catalog); this
//!   module stores what the owner chose and never invents support.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use futures::StreamExt;
use rally_ai::catalog::local::{configured, Kind};
use rally_server::rally_api::{
    LocalPreset, LocalPresetApplyRequest, LocalPresetProbeRequest, LocalPresetProbeResult,
    LocalPresetSaveRequest, LocalPresetsState,
};
use rally_server::ApiError;
use serde_json::Value;

/// The preset store file, beside the owner's `rally.json`.
const FILE: &str = "local-presets.json";
const MAX_PRESETS: usize = 100;
const MAX_NAME_CHARS: usize = 80;
const MAX_MODEL_CHARS: usize = 256;
const MAX_TEMPLATE_CHARS: usize = 20_000;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Serializes read-modify-write so two updates cannot land over each other.
/// Reads stay lock-free (the file lands by atomic rename).
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn typed(status: StatusCode, tag: &str, message: impl Into<String>) -> ApiError {
    ApiError::Typed { status, body: serde_json::json!({ "_tag": tag, "message": message.into() }) }
}
fn invalid(message: impl Into<String>) -> ApiError {
    typed(StatusCode::BAD_REQUEST, "LocalPresetInvalid", message)
}
fn not_found(message: impl Into<String>) -> ApiError {
    typed(StatusCode::NOT_FOUND, "LocalPresetNotFound", message)
}
fn failed(message: impl Into<String>) -> ApiError {
    typed(StatusCode::INTERNAL_SERVER_ERROR, "LocalPresetFailed", message)
}

pub fn config_dir() -> PathBuf {
    rally_util::Global::resolve().config
}

fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

fn kind_of(provider_id: &str) -> Result<Kind, ApiError> {
    Kind::from_provider_id(provider_id.trim()).ok_or_else(|| {
        invalid(format!(
            "providerId: {provider_id:?} is not a local provider — presets only cover lmstudio, ollama and vllm, never a cloud or paid provider"
        ))
    })
}

fn validate_save(request: &LocalPresetSaveRequest) -> Result<Kind, ApiError> {
    let kind = kind_of(&request.provider_id)?;
    let name = request.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Err(invalid(format!("name: enter 1–{MAX_NAME_CHARS} characters")));
    }
    let model = request.model_id.trim();
    if model.is_empty() || model.chars().count() > MAX_MODEL_CHARS || model.chars().any(char::is_whitespace) {
        return Err(invalid("modelId: enter the exact model id the local server lists (no spaces)"));
    }
    if let Some(effort) = &request.effort {
        let effort = effort.trim();
        if effort.is_empty() || effort.len() > 64 || effort.chars().any(char::is_whitespace) {
            return Err(invalid("effort: use a reasoning variant id the model offers, or leave it unset"));
        }
    }
    if let Some(temperature) = request.temperature {
        if !temperature.is_finite() || !(0.0..=2.0).contains(&temperature) {
            return Err(invalid("temperature: use a number between 0 and 2, or leave it unset"));
        }
    }
    if let Some(context) = request.context_tokens {
        if context == 0 || context > 10_000_000 {
            return Err(invalid("contextTokens: use a positive token count, or leave it unset"));
        }
    }
    if request.template.chars().count() > MAX_TEMPLATE_CHARS {
        return Err(invalid(format!("template: at most {MAX_TEMPLATE_CHARS} characters")));
    }
    Ok(kind)
}

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

fn read_state(dir: &Path) -> Result<LocalPresetsState, ApiError> {
    let path = dir.join(FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(LocalPresetsState::default()),
        Err(e) => return Err(failed(format!("Could not read {}: {e}", path.display()))),
    };
    if text.trim().is_empty() {
        return Ok(LocalPresetsState::default());
    }
    serde_json::from_str(&text).map_err(|e| {
        failed(format!("{} is not a valid preset store ({e}); fix or remove it — presets were not changed", path.display()))
    })
}

fn write_state(dir: &Path, state: &LocalPresetsState) -> Result<(), ApiError> {
    std::fs::create_dir_all(dir).map_err(|e| failed(format!("Could not create {}: {e}", dir.display())))?;
    let path = dir.join(FILE);
    let tmp = dir.join(format!(".{FILE}.tmp-{}", std::process::id()));
    let text = serde_json::to_string_pretty(state).map_err(|e| failed(e.to_string()))?;
    std::fs::write(&tmp, format!("{text}\n")).map_err(|e| failed(format!("Could not write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, &path).map_err(|e| failed(format!("Could not replace {}: {e}", path.display())))
}

fn new_id(state: &LocalPresetsState) -> String {
    // Time + a counter suffix until unique; ids are opaque to the client.
    let base = now_ms() as u64;
    for n in 0.. {
        let id = format!("preset-{base:x}-{n}");
        if !state.presets.iter().any(|p| p.id == id) {
            return id;
        }
    }
    unreachable!()
}

pub fn list(dir: &Path) -> Result<LocalPresetsState, ApiError> {
    read_state(dir)
}

pub fn save(dir: &Path, request: LocalPresetSaveRequest) -> Result<LocalPresetsState, ApiError> {
    let kind = validate_save(&request)?;
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = read_state(dir)?;
    let now = now_ms();
    let fields = |preset: &mut LocalPreset| {
        preset.name = request.name.trim().to_string();
        preset.provider_id = kind.provider_id().to_string();
        preset.model_id = request.model_id.trim().to_string();
        preset.effort = request.effort.as_ref().map(|e| e.trim().to_string()).filter(|e| !e.is_empty());
        preset.temperature = request.temperature;
        preset.context_tokens = request.context_tokens;
        preset.template = request.template.clone();
        preset.updated_at = now;
    };
    match request.id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => {
            let preset = state
                .presets
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or_else(|| not_found(format!("No preset {id:?} to edit")))?;
            fields(preset);
        }
        None => {
            if state.presets.len() >= MAX_PRESETS {
                return Err(invalid(format!("At most {MAX_PRESETS} presets; delete one first")));
            }
            let mut preset = LocalPreset {
                id: new_id(&state),
                name: String::new(),
                provider_id: String::new(),
                model_id: String::new(),
                effort: None,
                temperature: None,
                context_tokens: None,
                template: String::new(),
                created_at: now,
                updated_at: now,
            };
            fields(&mut preset);
            state.presets.push(preset);
        }
    }
    write_state(dir, &state)?;
    Ok(state)
}

pub fn delete(dir: &Path, id: &str) -> Result<LocalPresetsState, ApiError> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = read_state(dir)?;
    let before = state.presets.len();
    state.presets.retain(|p| p.id != id);
    if state.presets.len() == before {
        return Err(not_found(format!("No preset {id:?} to delete")));
    }
    if state.active_preset_id.as_deref() == Some(id) {
        // The applied marker goes; the recorded previous selection stays so
        // the owner can still revert to what the preset displaced.
        state.active_preset_id = None;
    }
    write_state(dir, &state)?;
    Ok(state)
}

pub fn apply(dir: &Path, request: LocalPresetApplyRequest) -> Result<LocalPresetsState, ApiError> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = read_state(dir)?;
    if !state.presets.iter().any(|p| p.id == request.id) {
        return Err(not_found(format!("No preset {:?} to apply", request.id)));
    }
    // The recorded previous selection is the revert target: what the first
    // applied preset displaced. Applying a second preset (or re-applying the
    // active one) must not overwrite it with a preset's own selection, or
    // revert would land on the first preset instead of the original. Only a
    // fresh apply — nothing active, no revert target recorded — records the
    // displaced selection. (Deleting the active preset clears the marker but
    // keeps the target, so that case is covered by the second condition.)
    if state.active_preset_id.is_none() && state.previous_selection.is_none() {
        state.previous_selection = Some(request.current_selection);
    }
    state.active_preset_id = Some(request.id);
    write_state(dir, &state)?;
    Ok(state)
}

pub fn revert(dir: &Path) -> Result<LocalPresetsState, ApiError> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut state = read_state(dir)?;
    state.active_preset_id = None;
    // The recorded previous selection is consumed by this revert: the
    // response still carries it for the client to restore, but it is not
    // kept on disk, so a second revert cannot resurrect a stale selection.
    let previous = state.previous_selection.take();
    write_state(dir, &state)?;
    state.previous_selection = previous;
    Ok(state)
}

// ---------------------------------------------------------------------------
// Latency probe (local endpoints only)
// ---------------------------------------------------------------------------

/// The configured `providers.<id>.settings` from the owner's `rally.json`
/// (the same settings discovery folds; location-level overrides are not
/// read here). A missing/unreadable config means defaults, not an error.
fn configured_settings(dir: &Path, provider_id: &str) -> Option<serde_json::Map<String, Value>> {
    let text = std::fs::read_to_string(dir.join("rally.json")).ok()?;
    let root: Value = serde_json::from_str(&text).ok()?;
    root.get("providers")?.get(provider_id)?.get("settings")?.as_object().cloned()
}

/// Loopback, private, link-local, or a `.local` / `localhost` name. Anything
/// else — including a public hostname that might resolve locally — is not
/// probed: a preset must never become a route to a cloud endpoint.
fn is_local_host(host: &str) -> bool {
    let host = host.trim().trim_matches(['[', ']']).to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unicast_link_local()
                || (ip.segments()[0] & 0xfe00) == 0xfc00 // unique-local fc00::/7
        }
        Err(_) => false,
    }
}

fn models_path(kind: Kind) -> &'static str {
    match kind {
        Kind::LmStudio => "/api/v1/models",
        Kind::Ollama => "/api/tags",
        Kind::Vllm => "/v1/models",
    }
}

/// Whether a models-list body names `model_id` (each server's own shape).
fn body_lists_model(kind: Kind, body: &Value, model_id: &str) -> bool {
    let rows = match kind {
        Kind::Ollama => body.get("models").and_then(Value::as_array),
        Kind::LmStudio => body.get("models").and_then(Value::as_array),
        Kind::Vllm => body.get("data").and_then(Value::as_array),
    };
    rows.is_some_and(|rows| {
        rows.iter().any(|row| {
            ["id", "name", "model", "key"]
                .iter()
                .any(|field| row.get(field).and_then(Value::as_str) == Some(model_id))
        })
    })
}

pub async fn probe(dir: &Path, request: LocalPresetProbeRequest) -> Result<LocalPresetProbeResult, ApiError> {
    let kind = kind_of(&request.provider_id)?;
    let settings = configured_settings(dir, kind.provider_id());
    let source = configured(kind, settings.as_ref(), Some(kind.origin()));
    probe_source(kind, &source.base_url, source.endpoint(models_path(kind)), source.api_key.as_deref(), &request).await
}

/// The probe core, split out so tests can point it at a mock endpoint.
async fn probe_source(
    kind: Kind,
    base_url: &str,
    models_url: Option<String>,
    api_key: Option<&str>,
    request: &LocalPresetProbeRequest,
) -> Result<LocalPresetProbeResult, ApiError> {
    let endpoint = base_url.to_string();
    let unreachable = |message: String| LocalPresetProbeResult {
        provider_id: kind.provider_id().to_string(),
        endpoint: endpoint.clone(),
        reachable: false,
        ping_ms: None,
        first_token_ms: None,
        model_found: None,
        message,
    };
    let Some(models_url) = models_url else {
        return Ok(unreachable(format!("{} has no usable http(s) endpoint configured", kind.name())));
    };
    let host = url::Url::parse(&models_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    if !is_local_host(&host) {
        return Ok(unreachable(format!(
            "Refusing to probe {host:?}: presets only talk to local-network endpoints, never a cloud host"
        )));
    }
    let client = reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| failed(e.to_string()))?;
    let mut ping = client.get(&models_url);
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        ping = ping.bearer_auth(key);
    }
    let started = Instant::now();
    let response = match ping.send().await {
        Ok(response) => response,
        Err(e) => {
            return Ok(unreachable(format!(
                "{} not reachable at {endpoint} ({}) — start the local server, then probe again",
                kind.name(),
                if e.is_timeout() { "timed out".to_string() } else { "connection failed".to_string() }
            )));
        }
    };
    let status = response.status();
    let body: Value = response.json().await.unwrap_or(Value::Null);
    let ping_ms = started.elapsed().as_secs_f64() * 1000.0;
    if !status.is_success() {
        return Ok(LocalPresetProbeResult {
            provider_id: kind.provider_id().to_string(),
            endpoint,
            reachable: false,
            ping_ms: Some(ping_ms),
            first_token_ms: None,
            model_found: None,
            message: format!("{} answered HTTP {} on its models list", kind.name(), status.as_u16()),
        });
    }
    let model_found = request
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|model| body_lists_model(kind, &body, model));

    let mut first_token_ms = None;
    let mut note = String::new();
    if request.first_token {
        match first_token(&client, base_url, api_key, request.model_id.as_deref()).await {
            Ok(ms) => first_token_ms = Some(ms),
            Err(message) => note = format!(" First-token check: {message}"),
        }
    }
    Ok(LocalPresetProbeResult {
        provider_id: kind.provider_id().to_string(),
        endpoint,
        reachable: true,
        ping_ms: Some(ping_ms),
        first_token_ms,
        model_found,
        message: format!("{} answered its models list.{note}", kind.name()),
    })
}

/// One benign 1-token streamed completion; time to the first data chunk
/// that carries content. The fixture text is fixed and harmless.
async fn first_token(
    client: &reqwest::Client,
    base_url: &str,
    api_key: Option<&str>,
    model_id: Option<&str>,
) -> Result<f64, String> {
    let model = model_id.map(str::trim).filter(|m| !m.is_empty()).ok_or("no model selected")?;
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let mut call = client.post(&url).json(&serde_json::json!({
        "model": model,
        "messages": [{ "role": "user", "content": "Reply with: ok" }],
        "max_tokens": 1,
        "stream": true,
    }));
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        call = call.bearer_auth(key);
    }
    let started = Instant::now();
    let response = call.send().await.map_err(|_| "request failed".to_string())?;
    if !response.status().is_success() {
        return Err(format!("server answered HTTP {}", response.status().as_u16()));
    }
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "stream failed".to_string())?;
        let text = String::from_utf8_lossy(&chunk);
        if text.contains("\"content\"") || text.contains("\"text\"") {
            return Ok(started.elapsed().as_secs_f64() * 1000.0);
        }
    }
    Err("stream ended with no token".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_server::rally_api::LocalPresetSelection;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn save_request(provider: &str, model: &str) -> LocalPresetSaveRequest {
        LocalPresetSaveRequest {
            id: None,
            name: "Desk coder".into(),
            provider_id: provider.into(),
            model_id: model.into(),
            effort: None,
            temperature: Some(0.2),
            context_tokens: Some(32768),
            template: "You are a careful coding assistant.".into(),
        }
    }

    #[test]
    fn crud_apply_revert_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let state = save(dir.path(), save_request("ollama", "qwen3:8b")).unwrap();
        assert_eq!(state.presets.len(), 1);
        let id = state.presets[0].id.clone();
        assert_eq!(state.presets[0].temperature, Some(0.2));

        // Edit keeps identity and creation time.
        let mut edit = save_request("ollama", "qwen3:14b");
        edit.id = Some(id.clone());
        edit.name = "Bigger coder".into();
        let state = save(dir.path(), edit).unwrap();
        assert_eq!(state.presets[0].model_id, "qwen3:14b");
        assert_eq!(state.presets[0].name, "Bigger coder");

        // Apply records the displaced selection; re-apply does not clobber it.
        let previous = LocalPresetSelection {
            default_model: "some-cloud-model".into(),
            provider_id: Some("openai".into()),
            effort: Some("high".into()),
        };
        let applied = apply(
            dir.path(),
            LocalPresetApplyRequest { id: id.clone(), current_selection: previous.clone() },
        )
        .unwrap();
        assert_eq!(applied.active_preset_id.as_deref(), Some(id.as_str()));
        assert_eq!(applied.previous_selection, Some(previous.clone()));
        let reapplied = apply(
            dir.path(),
            LocalPresetApplyRequest {
                id: id.clone(),
                current_selection: LocalPresetSelection { default_model: "qwen3:14b".into(), ..Default::default() },
            },
        )
        .unwrap();
        assert_eq!(reapplied.previous_selection, Some(previous));

        // Revert clears active and returns previous for the client to
        // restore, but consumes it on disk.
        let reverted = revert(dir.path()).unwrap();
        assert_eq!(reverted.active_preset_id, None);
        assert!(reverted.previous_selection.is_some());
        assert!(list(dir.path()).unwrap().previous_selection.is_none());

        // Persisted on disk; delete removes it.
        assert_eq!(list(dir.path()).unwrap().presets.len(), 1);
        assert!(delete(dir.path(), &id).unwrap().presets.is_empty());
        assert!(delete(dir.path(), &id).is_err());
    }

    #[test]
    fn applying_a_second_preset_keeps_the_original_revert_target() {
        let dir = tempfile::tempdir().unwrap();
        let a = save(dir.path(), save_request("ollama", "qwen3:8b")).unwrap().presets[0].id.clone();
        let mut second = save_request("vllm", "llama-3");
        second.name = "Second".into();
        let state = save(dir.path(), second).unwrap();
        let b = state.presets.iter().find(|p| p.name == "Second").unwrap().id.clone();

        let original = LocalPresetSelection {
            default_model: "some-cloud-model".into(),
            provider_id: Some("openai".into()),
            effort: Some("high".into()),
        };
        let applied_a = apply(
            dir.path(),
            LocalPresetApplyRequest { id: a, current_selection: original.clone() },
        )
        .unwrap();
        assert_eq!(applied_a.previous_selection, Some(original.clone()));

        // Applying B while A is active: the client reports A's selection as
        // current, but the revert target stays the original.
        let applied_b = apply(
            dir.path(),
            LocalPresetApplyRequest {
                id: b.clone(),
                current_selection: LocalPresetSelection {
                    default_model: "qwen3:8b".into(),
                    provider_id: Some("ollama".into()),
                    effort: None,
                },
            },
        )
        .unwrap();
        assert_eq!(applied_b.active_preset_id.as_deref(), Some(b.as_str()));
        assert_eq!(applied_b.previous_selection, Some(original.clone()));

        let reverted = revert(dir.path()).unwrap();
        assert_eq!(reverted.previous_selection, Some(original));
        assert!(list(dir.path()).unwrap().previous_selection.is_none());
    }

    #[test]
    fn cloud_providers_and_bad_settings_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(save(dir.path(), save_request("openai", "gpt-5")).is_err());
        let mut bad = save_request("vllm", "model with spaces");
        assert!(save(dir.path(), bad.clone()).is_err());
        bad.model_id = "ok-model".into();
        bad.temperature = Some(9.0);
        assert!(save(dir.path(), bad).is_err());
        assert!(list(dir.path()).unwrap().presets.is_empty(), "nothing persisted on refusal");
    }

    #[test]
    fn local_host_gate() {
        for host in ["127.0.0.1", "localhost", "192.168.1.20", "10.0.0.5", "172.16.0.9", "::1", "nas.local"] {
            assert!(is_local_host(host), "{host}");
        }
        for host in ["api.openai.com", "8.8.8.8", "example.com", ""] {
            assert!(!is_local_host(host), "{host}");
        }
    }

    /// A labelled mock local endpoint: serves the models list and one
    /// streamed token, so ping + first-token are measured for real against
    /// loopback (no local model server exists in this VM).
    fn mock_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 4096];
                let read = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]);
                let (content_type, body) = if request.contains("/chat/completions") {
                    (
                        "text/event-stream",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n".to_string(),
                    )
                } else {
                    (
                        "application/json",
                        "{\"data\":[{\"id\":\"mock-model\",\"owned_by\":\"vllm\"}]}".to_string(),
                    )
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        format!("http://{addr}/v1")
    }

    #[tokio::test]
    async fn probe_measures_mock_endpoint_and_reports_unreachable_honestly() {
        let base = mock_server();
        let request = LocalPresetProbeRequest {
            provider_id: "vllm".into(),
            model_id: Some("mock-model".into()),
            first_token: true,
        };
        let result = probe_source(Kind::Vllm, &base, Some(format!("{base}/models")), None, &request)
            .await
            .unwrap();
        assert!(result.reachable, "{}", result.message);
        assert!(result.ping_ms.is_some_and(|ms| ms >= 0.0));
        assert!(result.first_token_ms.is_some_and(|ms| ms >= 0.0));
        assert_eq!(result.model_found, Some(true));

        // Nothing listening: honest unreachable, no invented numbers.
        let dead = "http://127.0.0.1:9/v1";
        let result = probe_source(Kind::Vllm, dead, Some(format!("{dead}/models")), None, &request)
            .await
            .unwrap();
        assert!(!result.reachable);
        assert_eq!(result.ping_ms, None);
        assert!(result.message.contains("not reachable"));

        // A public host is refused before any request is made.
        let cloud = "https://api.example.com/v1";
        let result = probe_source(Kind::Vllm, cloud, Some(format!("{cloud}/models")), None, &request)
            .await
            .unwrap();
        assert!(!result.reachable);
        assert!(result.message.contains("Refusing to probe"));
    }
}
