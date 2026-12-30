//! `/api/rally/custom-models`: user-declared OpenAI-compatible providers, managed from the GUI.
//!
//! The provider/model declaration lives in the owner's own config file
//! (`<config>/rally.json`, i.e. `~/.config/rally/rally.json`) under `providers.<id>` — the same
//! place the TUI's "Add a custom provider…" writes and the catalog already reads configured
//! providers from. rally never writes another tool's config (see `AGENTS.md`). Writes go
//! through the JSONC editor one leaf at a time, so comments and unrelated keys — including
//! unknown keys inside the provider/model being edited — survive; the file lands atomically
//! (temp file + rename) with `0600` permissions.
//!
//! The API key never touches the config file. It is stored as the active `Key` credential of
//! the integration named by the provider id (config providers register a manual-key method
//! under their own id, `rally_ai::catalog::config::ConfigProviders::integrations`), so the
//! catalog resolves it exactly like a key typed into the connect flow. A legacy
//! `settings.apiKey` found in the config is migrated into the credential store on the next
//! save (and removed from the file), never silently dropped. Providers declared by the TUI
//! name an `env` variable instead; that still counts as "has a key" here and is used for the
//! connection test, but clearing only removes stored credentials — the variable is the
//! owner's shell, not ours to unset.
//!
//! Accounts: one config provider entry per account. An entry may name a `canonical` catalog
//! provider (the service it is an account of) plus a `rallyAccountLabel` unknown key (the
//! owner's "Account 1" label; the config parser ignores unknown keys). The catalog inherits
//! the canonical provider's package/settings and each listed model's metadata, so an account
//! entry only needs its name, its listed models and its own credential — distinct provider
//! ids keep distinct keys, model lists and routing. The batch save form upserts a whole
//! account at once; `GET /api/rally/provider-catalog` projects the models.dev snapshots for
//! the picker that feeds it.
//!
//! Reload: after a save/delete the engine reloads every loaded location (the same
//! `reload_location` the shell-setting write uses), and the per-location config watcher would
//! catch the file change on its own; no restart is needed. A location that is not loaded yet
//! reads the new config when it boots.
//!
//! Wiring note: `impl RallyApi for Engine` lives in `rally_import.rs`; this module registers
//! a delegating wrapper ([`CustomModelsApi`]) around the engine instead of adding a second
//! impl block there. If the four methods are ever folded into that impl, delete the wrapper.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use rally_ai::credentials::{CreateCredential, Credential, CredentialStore, CredentialUpdate, CredentialValue};
use rally_server::rally_api::{
    CustomModelDeleteRequest, CustomModelInfo, CustomModelSaveRequest, CustomModelTestRequest,
    CustomModelTestResult, CustomProviderDeleteRequest, CustomProviderInfo, DiscoveredModel,
    ProviderCatalogModel, ProviderCatalogProvider,
};
use rally_server::ApiError;
use serde_json::{Map, Value};

use crate::engine::Engine;

/// Rally's own writable config file name (`rally_config::discovery::WRITE_NAME`).
const FILE: &str = "rally.json";
/// The package every custom OpenAI-compatible endpoint uses (`Config.Provider.package`); the
/// same value the TUI writes (`rally_tui::app::provider_add::OPENAI_COMPATIBLE`).
const PACKAGE: &str = "@opencode/ai/providers/openai-compatible";
/// Serializes config+credential mutations so two saves cannot read-modify-write over each
/// other. Reads and probes stay lock-free (the file lands by atomic rename).
static WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn typed(status: StatusCode, tag: &str, message: impl Into<String>) -> ApiError {
    ApiError::Typed { status, body: serde_json::json!({ "_tag": tag, "message": message.into() }) }
}
fn invalid(message: impl Into<String>) -> ApiError {
    typed(StatusCode::BAD_REQUEST, "CustomModelInvalid", message)
}
fn not_found(message: impl Into<String>) -> ApiError {
    typed(StatusCode::NOT_FOUND, "CustomModelNotFound", message)
}
fn conflict(message: impl Into<String>) -> ApiError {
    typed(StatusCode::CONFLICT, "CustomModelConflict", message)
}
fn failed(message: impl Into<String>) -> ApiError {
    typed(StatusCode::INTERNAL_SERVER_ERROR, "CustomModelFailed", message)
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// Provider id as the GUI validates it: letters, digits, dots, dashes, underscores, starting
/// alphanumeric — no spaces or slashes (a slash would make `provider/model` unaddressable).
fn validate_provider_id(raw: &str) -> Result<String, ApiError> {
    let id = raw.trim();
    let ok = !id.is_empty()
        && id.len() <= 128
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(id.to_string())
    } else {
        Err(invalid("providerId: use letters, numbers, dots, dashes or underscores — no spaces or slashes"))
    }
}

/// Model id: the exact id the provider expects. Slashes are allowed (router-style ids like
/// `openai/gpt-4o`); whitespace and `#` (the variant separator in model references) are not.
fn validate_model_id(field: &str, raw: &str) -> Result<String, ApiError> {
    let id = raw.trim();
    let ok = !id.is_empty()
        && id.len() <= 256
        && !id.starts_with('/')
        && !id.ends_with('/')
        && !id.chars().any(|c| c.is_whitespace() || c.is_control() || c == '#');
    if ok {
        Ok(id.to_string())
    } else {
        Err(invalid(format!("{field}: enter the exact model id the provider expects, with no spaces")))
    }
}

fn validate_name(field: &str, raw: &str) -> Result<String, ApiError> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
        Err(invalid(format!("{field}: a name is required (200 characters at most)")))
    } else {
        Ok(name.to_string())
    }
}

/// A freshly typed key, trimmed; blank means "keep the saved one".
fn validate_api_key(raw: &Option<String>) -> Result<Option<String>, ApiError> {
    let Some(raw) = raw else { return Ok(None) };
    let key = raw.trim();
    if key.is_empty() {
        return Ok(None);
    }
    if key.len() > 8192 || key.chars().any(char::is_control) {
        return Err(invalid("apiKey: that does not look like an API key"));
    }
    Ok(Some(key.to_string()))
}

fn validate_limit(field: &str, value: Option<u64>) -> Result<Option<u64>, ApiError> {
    match value {
        Some(v) if v == 0 || v > 1_000_000_000 => {
            Err(invalid(format!("{field}: enter a whole number of tokens, or leave it blank")))
        }
        other => Ok(other),
    }
}

/// A parsed, normalized base URL. Hand-parsed (no `url` dependency in this crate): the rules
/// are deliberately stricter than a browser's — http/https only, no embedded credentials, no
/// query or fragment, no whitespace/backslash/dot-segments.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BaseUrl {
    /// `scheme://host[:port][/path]` with scheme/host lowercased and no trailing slash.
    normalized: String,
    scheme: String,
    /// Host as written in the authority (bracketed for IPv6), lowercased.
    authority_host: String,
    /// Host without brackets, lowercased — for DNS/SSRF checks.
    host: String,
    port: Option<u16>,
    /// Path without trailing slash; empty for a bare origin.
    path: String,
}

impl BaseUrl {
    fn effective_port(&self) -> u16 {
        self.port.unwrap_or(if self.scheme == "https" { 443 } else { 80 })
    }
    fn origin(&self) -> String {
        match self.port {
            Some(port) => format!("{}://{}:{}", self.scheme, self.authority_host, port),
            None => format!("{}://{}", self.scheme, self.authority_host),
        }
    }
    fn models_path(&self) -> String {
        format!("{}/models", self.path)
    }
}

fn parse_base_url(raw: &str) -> Result<BaseUrl, ApiError> {
    let reject = |why: &str| {
        invalid(format!(
            "baseUrl: enter a full http:// or https:// URL such as https://api.example.com/v1 ({why})"
        ))
    };
    let url = raw.trim();
    if url.is_empty() {
        return Err(reject("it is empty"));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return Err(reject("no spaces or backslashes"));
    }
    if url.contains('?') || url.contains('#') {
        return Err(reject("no query string or fragment"));
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(reject("missing scheme"));
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(reject("only http and https"));
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.contains('@') {
        return Err(reject("no embedded credentials — put the key in the API key field"));
    }
    let (host, authority_host, port) = parse_authority(authority).ok_or_else(|| reject("invalid host or port"))?;
    let path = path.trim_end_matches('/');
    if path.split('/').any(|segment| segment == "." || segment == "..") {
        return Err(reject("no . or .. path segments"));
    }
    let mut normalized = format!("{scheme}://{authority_host}");
    if let Some(port) = port {
        normalized.push_str(&format!(":{port}"));
    }
    normalized.push_str(path);
    Ok(BaseUrl { normalized, scheme, authority_host, host, port, path: path.to_string() })
}

/// `host`, `host:port`, `[v6]`, `[v6]:port` → (host, authority host, port).
fn parse_authority(authority: &str) -> Option<(String, String, Option<u16>)> {
    let parse_port = |text: &str| -> Option<u16> {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        match text.parse::<u32>() {
            Ok(port) if (1..=65535).contains(&port) => Some(port as u16),
            _ => None,
        }
    };
    if let Some(rest) = authority.strip_prefix('[') {
        let (inside, after) = rest.split_once(']')?;
        let addr: std::net::Ipv6Addr = inside.parse().ok()?;
        let port = match after {
            "" => None,
            _ => Some(parse_port(after.strip_prefix(':')?)?),
        };
        let host = addr.to_string();
        return Some((host.clone(), format!("[{host}]"), port));
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(parse_port(port)?)),
        None => (authority, None),
    };
    if host.is_empty() || host.len() > 253 || host.contains(':') {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host).to_string();
    // Labels of letters/digits/dash/underscore (underscore for LAN names); no empty label,
    // no leading/trailing dash. An all-numeric dotted host must be a real IPv4 address.
    let labels: Vec<&str> = host.split('.').collect();
    for label in &labels {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return None;
        }
    }
    if labels.iter().all(|label| label.bytes().all(|b| b.is_ascii_digit())) && host.parse::<std::net::Ipv4Addr>().is_err() {
        return None;
    }
    Some((host.clone(), host, port))
}

// ---------------------------------------------------------------------------
// Config file: read, project, write
// ---------------------------------------------------------------------------

/// The owner's config document: raw text (for comment-preserving edits) plus its parsed root.
/// A missing/empty file is an empty document, not an error.
struct ConfigDoc {
    text: String,
    root: Value,
    exists: bool,
}

fn read_config(dir: &Path) -> Result<ConfigDoc, ApiError> {
    let path = dir.join(FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ConfigDoc { text: String::new(), root: Value::Object(Map::new()), exists: false });
        }
        Err(e) => return Err(failed(format!("Could not read {}: {e}", path.display()))),
    };
    if text.trim().is_empty() {
        return Ok(ConfigDoc { text, root: Value::Object(Map::new()), exists: true });
    }
    let (value, errors) = rally_config::jsonc_edit::parse(&text, rally_config::jsonc_edit::ParseOptions::default());
    match value {
        Some(value) if errors.is_empty() && value.is_object() => Ok(ConfigDoc { text, root: value, exists: true }),
        _ => Err(failed(format!(
            "{} is not valid JSON/JSONC with an object at the top; fix it by hand — custom models were not changed",
            path.display()
        ))),
    }
}

/// `providers` as an object; absent is empty, present-but-not-an-object is the owner's to fix.
fn providers_of<'a>(root: &'a Value, path: &Path) -> Result<&'a Map<String, Value>, ApiError> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    match root.get("providers") {
        None => Ok(EMPTY.get_or_init(Map::new)),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err(failed(format!(
            "\"providers\" in {} is not an object; fix it by hand — custom models were not changed",
            path.display()
        ))),
    }
}

fn string_field<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn modality_list(capabilities: Option<&Map<String, Value>>, key: &str) -> Option<Vec<String>> {
    capabilities
        .and_then(|cap| cap.get(key))
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect())
}

/// One config model entry as the wire type, with catalog defaults applied (tools on, image
/// input on, image output off) so the GUI shows the effective capabilities.
fn project_model(model_id: &str, value: &Value) -> CustomModelInfo {
    let empty = Map::new();
    let model = value.as_object().unwrap_or(&empty);
    let capabilities = model.get("capabilities").and_then(Value::as_object);
    let limit = model.get("limit").and_then(Value::as_object);
    let limit_value = |key: &str| {
        limit
            .and_then(|limit| limit.get(key))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
    };
    let input = modality_list(capabilities, "input");
    let output = modality_list(capabilities, "output");
    CustomModelInfo {
        model_id: model_id.to_string(),
        name: string_field(model, "name").unwrap_or(model_id).to_string(),
        context: limit_value("context"),
        output: limit_value("output"),
        tools: capabilities
            .and_then(|cap| cap.get("tools"))
            .and_then(Value::as_bool)
            .unwrap_or(true),
        image_input: input.map(|list| list.iter().any(|m| m == "image")).unwrap_or(true),
        image_output: output.map(|list| list.iter().any(|m| m == "image")).unwrap_or(false)
            || string_field(model, "type") == Some("image"),
        disabled: model.get("disabled").and_then(Value::as_bool).unwrap_or(false),
    }
}

/// Whether a provider entry already has a usable key somewhere the catalog would find one:
/// the active stored `Key` credential, a legacy `settings.apiKey`, or a set `env` variable.
fn provider_has_key(
    provider_id: &str,
    provider: &Map<String, Value>,
    active_keys: &HashMap<String, bool>,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> bool {
    if active_keys.get(provider_id).copied().unwrap_or(false) {
        return true;
    }
    if let Some(settings) = provider.get("settings").and_then(Value::as_object) {
        if string_field(settings, "apiKey").is_some() {
            return true;
        }
    }
    provider
        .get("env")
        .and_then(Value::as_array)
        .is_some_and(|names| {
            names.iter().filter_map(Value::as_str).any(|name| env(name).is_some_and(|v| !v.trim().is_empty()))
        })
}

fn project_providers(
    root: &Value,
    path: &Path,
    active_keys: &HashMap<String, bool>,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<Vec<CustomProviderInfo>, ApiError> {
    let mut providers = Vec::new();
    for (provider_id, value) in providers_of(root, path)? {
        let Some(provider) = value.as_object() else { continue };
        let models = provider
            .get("models")
            .and_then(Value::as_object)
            .map(|models| models.iter().map(|(id, model)| project_model(id, model)).collect())
            .unwrap_or_default();
        providers.push(CustomProviderInfo {
            provider_id: provider_id.clone(),
            provider_name: string_field(provider, "name").unwrap_or(provider_id).to_string(),
            base_url: provider
                .get("settings")
                .and_then(Value::as_object)
                .and_then(|settings| string_field(settings, "baseURL"))
                .unwrap_or_default()
                .to_string(),
            canonical_provider_id: string_field(provider, "canonical").map(str::to_string),
            account_label: string_field(provider, "rallyAccountLabel").map(str::to_string),
            has_api_key: provider_has_key(provider_id, provider, active_keys, env),
            models,
        });
    }
    Ok(providers)
}

/// Atomically replace `<dir>/rally.json` with `text`, owner-only (`0600`): temp file in the
/// same directory, permissions set before the rename so the file is never briefly readable.
fn write_config(dir: &Path, text: &str) -> Result<(), ApiError> {
    std::fs::create_dir_all(dir).map_err(|e| failed(format!("Could not create {}: {e}", dir.display())))?;
    let path = dir.join(FILE);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{FILE}.tmp-{}-{stamp}", std::process::id()));
    let write = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })();
    if let Err(e) = write {
        let _ = std::fs::remove_file(&tmp);
        return Err(failed(format!("Could not write {}: {e}", path.display())));
    }
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        failed(format!("Could not write {}: {e}", path.display()))
    })
}

/// One JSONC leaf edit (`value: None` deletes the property), preserving everything else.
fn edit(text: &str, path: &[&str], value: Option<&Value>, file: &Path) -> Result<String, ApiError> {
    let segments: Vec<rally_config::jsonc_edit::Segment> =
        path.iter().map(|segment| rally_config::jsonc_edit::Segment::Key((*segment).to_string())).collect();
    rally_config::jsonc_edit::apply_modify(text, &segments, value, &rally_config::jsonc_edit::ModifyOptions::formatted())
        .map_err(|e| failed(format!("Could not edit {}: {e}", file.display())))
}

/// Prove an edited document still parses before it lands.
fn verify(text: &str, file: &Path) -> Result<Value, ApiError> {
    let (value, errors) = rally_config::jsonc_edit::parse(text, rally_config::jsonc_edit::ParseOptions::default());
    match value {
        Some(value) if errors.is_empty() && value.is_object() => Ok(value),
        _ => Err(failed(format!(
            "Refusing to write {}: the edited document does not read back as valid JSONC",
            file.display()
        ))),
    }
}

// ---------------------------------------------------------------------------
// Credentials: the active `Key` of the integration named by the provider id
// ---------------------------------------------------------------------------

/// Integration id → whether its active (selected) credential is a non-empty `Key`.
/// `all()` is in list order, so the last row of an integration is the selected one.
async fn active_keys(store: &dyn CredentialStore) -> Result<HashMap<String, bool>, ApiError> {
    let all = store.all().await.map_err(|e| failed(format!("Could not read saved credentials: {e}")))?;
    let mut map = HashMap::new();
    for credential in &all {
        let is_key = matches!(&credential.value, CredentialValue::Key { key, .. } if !key.trim().is_empty());
        map.insert(credential.integration_id.clone(), is_key);
    }
    Ok(map)
}

/// The active credential of one provider, when it is a `Key`: (row, key).
async fn active_key(store: &dyn CredentialStore, provider_id: &str) -> Result<Option<(Credential, String)>, ApiError> {
    let rows = store
        .list(provider_id)
        .await
        .map_err(|e| failed(format!("Could not read saved credentials: {e}")))?;
    Ok(match rows.into_iter().last() {
        Some(row) => match &row.value {
            CredentialValue::Key { key, .. } if !key.trim().is_empty() => Some((row.clone(), key.clone())),
            _ => None,
        },
        None => None,
    })
}

/// Create or update the active `Key` credential. An active OAuth/external credential is left
/// alone and a new `Key` row is created (which becomes the selection). `label` (the account
/// label) names the credential row, on create and on update alike; `None` keeps the row's
/// existing label.
async fn set_key(
    store: &dyn CredentialStore,
    provider_id: &str,
    key: &str,
    label: Option<&str>,
) -> Result<(), ApiError> {
    if let Some((row, _)) = active_key(store, provider_id).await? {
        let metadata = match &row.value {
            CredentialValue::Key { metadata, .. } => metadata.clone(),
            _ => None,
        };
        let update = CredentialUpdate {
            label: label.map(str::to_string),
            value: Some(CredentialValue::Key { key: key.to_string(), metadata }),
        };
        store
            .update(&row.id, update)
            .await
            .map_err(|e| failed(format!("Could not save the API key: {e}")))?;
        // Updating does not re-select; make sure this row is the active one.
        store
            .activate(&row.id)
            .await
            .map_err(|e| failed(format!("Could not save the API key: {e}")))?;
        return Ok(());
    }
    let mut input = CreateCredential::new(
        provider_id,
        CredentialValue::Key { key: key.to_string(), metadata: None },
    );
    input.label = label.map(str::to_string);
    store.create(input).await.map_err(|e| failed(format!("Could not save the API key: {e}")))?;
    Ok(())
}

/// Rename the active `Key` credential to the account label, when one is saved and the label
/// actually changed (an account rename without a new key still renames its credential).
async fn relabel_key(store: &dyn CredentialStore, provider_id: &str, label: &str) -> Result<(), ApiError> {
    if let Some((row, _)) = active_key(store, provider_id).await? {
        if row.label != label {
            let update = CredentialUpdate { label: Some(label.to_string()), value: None };
            store
                .update(&row.id, update)
                .await
                .map_err(|e| failed(format!("Could not rename the saved API key: {e}")))?;
        }
    }
    Ok(())
}

/// Remove every stored `Key` credential of a provider (the GUI's single-key concept: removing
/// only the active row would promote the next account and the key would not be cleared).
/// OAuth/external credentials are untouched.
async fn remove_keys(store: &dyn CredentialStore, provider_id: &str) -> Result<(), ApiError> {
    let rows = store
        .list(provider_id)
        .await
        .map_err(|e| failed(format!("Could not read saved credentials: {e}")))?;
    for row in rows.iter().filter(|row| matches!(row.value, CredentialValue::Key { .. })) {
        store
            .remove(&row.id)
            .await
            .map_err(|e| failed(format!("Could not remove the saved API key: {e}")))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// List / save / delete
// ---------------------------------------------------------------------------

pub async fn list(
    dir: &Path,
    store: &dyn CredentialStore,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<Vec<CustomProviderInfo>, ApiError> {
    let doc = read_config(dir)?;
    let keys = active_keys(store).await?;
    project_providers(&doc.root, &dir.join(FILE), &keys, env)
}

/// A tri-state account field: absent leaves the config leaf alone, an empty string removes
/// it, a value writes it. `None` = absent, `Some(None)` = remove, `Some(Some(v))` = write.
type TriState = Option<Option<String>>;

/// Validate a tri-state id field (`canonicalProviderId`): same shape as a provider id.
fn validate_tri_state_id(field: &str, raw: &Option<String>) -> Result<TriState, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(Some(None)),
        Some(value) => validate_provider_id(value)
            .map(|id| Some(Some(id)))
            .map_err(|_| invalid(format!("{field}: use letters, numbers, dots, dashes or underscores — no spaces or slashes"))),
    }
}

/// Validate the tri-state account label: a short human name ("Account 1").
fn validate_account_label(raw: &Option<String>) -> Result<TriState, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(Some(None)),
        Some(value) => {
            let label = value.trim();
            if label.chars().count() > 100 || label.chars().any(char::is_control) {
                Err(invalid("accountLabel: keep it to 100 characters at most"))
            } else {
                Ok(Some(Some(label.to_string())))
            }
        }
    }
}

/// Validate the tri-state package override: an npm-style package name or a native
/// `@opencode/ai/providers/…` path — no whitespace, no shell/URL punctuation.
fn validate_package(raw: &Option<String>) -> Result<TriState, ApiError> {
    match raw {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(Some(None)),
        Some(value) => {
            let package = value.trim();
            let ok = package.len() <= 256
                && package.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '@')
                && package
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '/' | '.' | '-' | '_' | ':'));
            if ok {
                Ok(Some(Some(package.to_string())))
            } else {
                Err(invalid("package: that does not look like a provider package name"))
            }
        }
    }
}

/// One validated model to upsert. `name: None` (batch only) keeps the existing entry's
/// name, or the model id for a new entry.
struct ValidModel {
    model_id: String,
    name: Option<String>,
    context: Option<u64>,
    output: Option<u64>,
    tools: bool,
    image_input: bool,
    image_output: bool,
    disabled: bool,
}

fn validate_limits(context: Option<u64>, output: Option<u64>) -> Result<(Option<u64>, Option<u64>), ApiError> {
    let context = validate_limit("context", context)?;
    let output = validate_limit("output", output)?;
    if let (Some(context), Some(output)) = (context, output) {
        if output > context {
            return Err(invalid("output: max output can't be larger than the context window"));
        }
    }
    Ok((context, output))
}

/// The batch model list: bounded, no duplicate ids (a duplicate would silently keep only
/// one of the two entries).
fn validate_batch(models: &[rally_server::rally_api::CustomModelInput]) -> Result<Vec<ValidModel>, ApiError> {
    if models.len() > 2000 {
        return Err(invalid("models: at most 2000 models in one save"));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(models.len());
    for (index, model) in models.iter().enumerate() {
        let model_id = validate_model_id(&format!("models[{index}].modelId"), &model.model_id)?;
        if !seen.insert(model_id.clone()) {
            return Err(invalid(format!("models: model \"{model_id}\" is listed twice")));
        }
        let name = match &model.name {
            Some(name) if !name.trim().is_empty() => {
                Some(validate_name(&format!("models[{index}].name"), name)?)
            }
            _ => None,
        };
        let (context, output) = validate_limits(model.context, model.output)?;
        out.push(ValidModel {
            model_id,
            name,
            context,
            output,
            tools: model.tools,
            image_input: model.image_input,
            image_output: model.image_output,
            disabled: model.disabled,
        });
    }
    Ok(out)
}

/// A validated save request. `models` is the batch list when the batch form was sent, else
/// the single legacy model; `batch` says which (the write path differs: batch entries are
/// merged whole, the legacy model is edited leaf by leaf).
struct ValidSave {
    provider_id: String,
    provider_name: String,
    /// `None` when the request sent an empty base URL (inherit; only valid with a
    /// canonical provider in effect — checked in `save`, which can see the config).
    base_url: Option<BaseUrl>,
    api_key: Option<String>,
    clear_api_key: bool,
    canonical: TriState,
    account_label: TriState,
    package: TriState,
    models: Vec<ValidModel>,
    batch: bool,
    replace_models: bool,
    original_model_id: Option<String>,
}

fn validate_save(request: &CustomModelSaveRequest) -> Result<ValidSave, ApiError> {
    let api_key = validate_api_key(&request.api_key)?;
    let clear_api_key = request.clear_api_key.unwrap_or(false);
    if clear_api_key && api_key.is_some() {
        return Err(invalid("apiKey: either type a replacement key or clear the saved one — not both"));
    }
    let base_url = if request.base_url.trim().is_empty() {
        None
    } else {
        Some(parse_base_url(&request.base_url)?)
    };
    let (models, batch, original_model_id) = match &request.models {
        Some(models) => (validate_batch(models)?, true, None),
        None => {
            let model_id = validate_model_id("modelId", &request.model_id)?;
            let original_model_id = match &request.original_model_id {
                Some(original) => {
                    let original = validate_model_id("originalModelId", original)?;
                    (original != model_id).then_some(original)
                }
                None => None,
            };
            let (context, output) = validate_limits(request.context, request.output)?;
            let model = ValidModel {
                model_id,
                name: Some(validate_name("name", &request.name)?),
                context,
                output,
                tools: request.tools,
                image_input: request.image_input,
                image_output: request.image_output,
                disabled: request.disabled,
            };
            (vec![model], false, original_model_id)
        }
    };
    Ok(ValidSave {
        provider_id: validate_provider_id(&request.provider_id)?,
        provider_name: validate_name("providerName", &request.provider_name)?,
        base_url,
        api_key,
        clear_api_key,
        canonical: validate_tri_state_id("canonicalProviderId", &request.canonical_provider_id)?,
        account_label: validate_account_label(&request.account_label)?,
        package: validate_package(&request.package)?,
        models,
        batch,
        replace_models: request.replace_models,
        original_model_id,
    })
}

/// The modality list to write: the existing list with `image` added/removed per the toggle
/// (other modalities like `audio` survive), always carrying `text`.
fn modalities(existing: Option<Vec<String>>, image: bool) -> Value {
    let mut list = existing.unwrap_or_else(|| vec!["text".to_string()]);
    list.retain(|modality| modality != "image");
    if !list.iter().any(|modality| modality == "text") {
        list.insert(0, "text".to_string());
    }
    if image {
        list.push("image".to_string());
    }
    Value::Array(list.into_iter().map(Value::String).collect())
}

/// Apply one tri-state provider leaf (`canonical`, `rallyAccountLabel`).
fn apply_tri_state(
    text: String,
    pid: &str,
    leaf: &str,
    value: &TriState,
    exists: bool,
    file: &Path,
) -> Result<String, ApiError> {
    match value {
        None => Ok(text),
        Some(Some(value)) => edit(&text, &["providers", pid, leaf], Some(&Value::String(value.clone())), file),
        Some(None) if exists => edit(&text, &["providers", pid, leaf], None, file),
        Some(None) => Ok(text),
    }
}

/// A batch model entry: the existing entry (unknown keys survive) with the batch fields
/// merged in, written back as one edit — a catalog account can list hundreds of models, and
/// leaf-by-leaf edits would reparse the document thousands of times. Comments inside the
/// edited entry itself are the one thing this does not preserve.
fn merged_model_entry(existing: Option<&Map<String, Value>>, model: &ValidModel) -> Value {
    let mut entry = existing.cloned().unwrap_or_default();
    match &model.name {
        Some(name) => {
            entry.insert("name".into(), Value::String(name.clone()));
        }
        None if !entry.contains_key("name") => {
            entry.insert("name".into(), Value::String(model.model_id.clone()));
        }
        None => {}
    }
    if model.image_output {
        entry.insert("type".into(), Value::String("image".into()));
    } else if string_field(&entry, "type") == Some("image") {
        entry.remove("type");
    }
    let mut capabilities = entry
        .get("capabilities")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let input = modalities(modality_list(Some(&capabilities), "input"), model.image_input);
    let output = modalities(modality_list(Some(&capabilities), "output"), model.image_output);
    capabilities.insert("tools".into(), Value::Bool(model.tools));
    capabilities.insert("input".into(), input);
    capabilities.insert("output".into(), output);
    entry.insert("capabilities".into(), Value::Object(capabilities));
    let mut limit = match entry.get("limit") {
        Some(Value::Object(limit)) => Some(limit.clone()),
        Some(_) if model.context.is_none() && model.output.is_none() => None, // leave it as found
        _ => Some(Map::new()),
    };
    if let Some(limit) = &mut limit {
        for (key, value) in [("context", model.context), ("output", model.output)] {
            match value {
                Some(value) => {
                    limit.insert(key.into(), Value::from(value));
                }
                None => {
                    limit.remove(key);
                }
            }
        }
        if limit.is_empty() {
            entry.remove("limit");
        } else {
            entry.insert("limit".into(), Value::Object(limit.clone()));
        }
    }
    if model.disabled {
        entry.insert("disabled".into(), Value::Bool(true));
    } else {
        entry.remove("disabled");
    }
    Value::Object(entry)
}

pub async fn save(
    dir: &Path,
    store: &dyn CredentialStore,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
    request: &CustomModelSaveRequest,
) -> Result<Vec<CustomProviderInfo>, ApiError> {
    let valid = validate_save(request)?;
    let _guard = WRITE_LOCK.lock().await;
    let file = dir.join(FILE);
    let doc = read_config(dir)?;
    let providers = providers_of(&doc.root, &file)?;
    let existing_provider = providers.get(&valid.provider_id);
    let empty = Map::new();
    let provider = match existing_provider {
        None => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => {
            return Err(conflict(format!(
                "providers.{} in {} is not an object; fix it by hand before editing it here",
                valid.provider_id,
                file.display()
            )));
        }
    };
    let models = match provider.get("models") {
        None => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => {
            return Err(conflict(format!(
                "providers.{}.models in {} is not an object; fix it by hand before editing it here",
                valid.provider_id,
                file.display()
            )));
        }
    };
    if let Some(settings) = provider.get("settings") {
        if !settings.is_object() {
            return Err(conflict(format!(
                "providers.{}.settings in {} is not an object; fix it by hand before editing it here",
                valid.provider_id,
                file.display()
            )));
        }
    }
    // The canonical provider in effect after this save: the sent value wins, an explicit
    // empty string clears it, an absent field keeps the config's. It decides inheritance —
    // an empty base URL and an omitted package inherit only when one is in effect, so a
    // legacy edit of a canonical account (which sends neither) keeps inheriting instead of
    // pinning the OpenAI-compatible package over the catalog's.
    let effective_canonical = match &valid.canonical {
        None => string_field(provider, "canonical").map(str::to_string),
        Some(value) => value.clone(),
    };
    if valid.base_url.is_none() && effective_canonical.is_none() {
        return Err(invalid(
            "baseUrl: enter a full http:// or https:// URL such as https://api.example.com/v1, \
             or choose a catalog provider to inherit its base URL",
        ));
    }
    // Package to write, or `None` to remove any override (inherit). An explicit package
    // always wins; without one, a canonical account inherits and a standalone provider
    // keeps the legacy OpenAI-compatible package.
    let package_write: Option<String> = match &valid.package {
        Some(value) => value.clone(),
        None if effective_canonical.is_some() => None,
        None => Some(PACKAGE.to_string()),
    };
    let effective_label = match &valid.account_label {
        None => string_field(provider, "rallyAccountLabel").map(str::to_string),
        Some(value) => value.clone(),
    };
    // Rename (legacy form only): the source must exist and the target must be free. Without
    // a rename this is an upsert — the GUI sends no `originalModelId` when editing a model
    // in place, and blocks duplicate adds client-side.
    let single = if valid.batch { None } else { Some(&valid.models[0]) };
    let source_id = single.map(|model| valid.original_model_id.as_deref().unwrap_or(&model.model_id));
    if let (Some(model), Some(source_id)) = (single, source_id) {
        if valid.original_model_id.is_some() {
            if !models.contains_key(source_id) {
                return Err(not_found(format!(
                    "model \"{source_id}\" does not exist on provider \"{}\"",
                    valid.provider_id
                )));
            }
            if models.contains_key(&model.model_id) {
                return Err(conflict(format!(
                    "model \"{}\" already exists on provider \"{}\"",
                    model.model_id, valid.provider_id
                )));
            }
        }
    }
    // Every entry being upserted must be an object we can merge into.
    for model in &valid.models {
        let check_id = if valid.original_model_id.is_some() {
            source_id.unwrap_or(&model.model_id)
        } else {
            &model.model_id
        };
        if let Some(value) = models.get(check_id) {
            if !value.is_object() {
                return Err(conflict(format!(
                    "providers.{}.models.{} in {} is not an object; fix it by hand before editing it here",
                    valid.provider_id,
                    check_id,
                    file.display()
                )));
            }
        }
    }
    let legacy_key = provider
        .get("settings")
        .and_then(Value::as_object)
        .and_then(|settings| string_field(settings, "apiKey"))
        .map(str::to_string);

    // Leaf edits only, so comments and unknown keys elsewhere in the document survive.
    let mut text = if doc.exists && !doc.text.trim().is_empty() {
        doc.text.clone()
    } else {
        "{\n  \"$schema\": \"https://opencode.ai/config.json\"\n}\n".to_string()
    };
    let pid = valid.provider_id.as_str();
    if let (Some(model), Some(original)) = (single, &valid.original_model_id) {
        // Move the whole model entry (unknown fields survive), then drop the old key.
        let moved = models.get(original).cloned().unwrap_or(Value::Object(Map::new()));
        text = edit(&text, &["providers", pid, "models", &model.model_id], Some(&moved), &file)?;
        text = edit(&text, &["providers", pid, "models", original], None, &file)?;
    }
    text = edit(&text, &["providers", pid, "name"], Some(&Value::String(valid.provider_name.clone())), &file)?;
    text = apply_tri_state(text, pid, "canonical", &valid.canonical, provider.contains_key("canonical"), &file)?;
    text = apply_tri_state(
        text,
        pid,
        "rallyAccountLabel",
        &valid.account_label,
        provider.contains_key("rallyAccountLabel"),
        &file,
    )?;
    match &package_write {
        Some(package) => {
            text = edit(&text, &["providers", pid, "package"], Some(&Value::String(package.clone())), &file)?;
        }
        None if provider.contains_key("package") => {
            text = edit(&text, &["providers", pid, "package"], None, &file)?;
        }
        None => {}
    }
    match &valid.base_url {
        Some(base_url) => {
            text = edit(
                &text,
                &["providers", pid, "settings", "baseURL"],
                Some(&Value::String(base_url.normalized.clone())),
                &file,
            )?;
        }
        // Empty base URL + canonical: remove the override so the catalog URL is inherited.
        None if provider
            .get("settings")
            .and_then(Value::as_object)
            .is_some_and(|settings| settings.contains_key("baseURL")) =>
        {
            text = edit(&text, &["providers", pid, "settings", "baseURL"], None, &file)?;
        }
        None => {}
    }
    if legacy_key.is_some() {
        text = edit(&text, &["providers", pid, "settings", "apiKey"], None, &file)?;
    }
    if valid.batch {
        for model in &valid.models {
            let existing = models.get(&model.model_id).and_then(Value::as_object);
            let entry = merged_model_entry(existing, model);
            text = edit(&text, &["providers", pid, "models", &model.model_id], Some(&entry), &file)?;
        }
        if valid.replace_models {
            let keep: std::collections::HashSet<&str> =
                valid.models.iter().map(|model| model.model_id.as_str()).collect();
            for existing_id in models.keys() {
                if !keep.contains(existing_id.as_str()) {
                    text = edit(&text, &["providers", pid, "models", existing_id], None, &file)?;
                }
            }
        }
    } else if let Some(model) = single {
        // Legacy single model: leaf edits, exactly as before.
        let mid = model.model_id.as_str();
        let existing_model = source_id
            .and_then(|source_id| models.get(source_id))
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let existing_capabilities = existing_model.get("capabilities").and_then(Value::as_object);
        let existing_limit = existing_model.get("limit").and_then(Value::as_object);
        let limit_remains = existing_limit.is_some_and(|limit| {
            limit.keys().any(|key| key != "context" && key != "output")
        }) || model.context.is_some()
            || model.output.is_some();
        let name = model.name.clone().unwrap_or_else(|| model.model_id.clone());
        text = edit(&text, &["providers", pid, "models", mid, "name"], Some(&Value::String(name)), &file)?;
        if model.image_output {
            text = edit(&text, &["providers", pid, "models", mid, "type"], Some(&Value::String("image".into())), &file)?;
        } else if string_field(existing_model, "type") == Some("image") {
            text = edit(&text, &["providers", pid, "models", mid, "type"], None, &file)?;
        }
        text = edit(
            &text,
            &["providers", pid, "models", mid, "capabilities", "tools"],
            Some(&Value::Bool(model.tools)),
            &file,
        )?;
        text = edit(
            &text,
            &["providers", pid, "models", mid, "capabilities", "input"],
            Some(&modalities(modality_list(existing_capabilities, "input"), model.image_input)),
            &file,
        )?;
        text = edit(
            &text,
            &["providers", pid, "models", mid, "capabilities", "output"],
            Some(&modalities(modality_list(existing_capabilities, "output"), model.image_output)),
            &file,
        )?;
        for (key, value) in [("context", model.context), ("output", model.output)] {
            match value {
                Some(value) => {
                    text = edit(
                        &text,
                        &["providers", pid, "models", mid, "limit", key],
                        Some(&Value::from(value)),
                        &file,
                    )?;
                }
                None if existing_limit.is_some_and(|limit| limit.contains_key(key)) => {
                    text = edit(&text, &["providers", pid, "models", mid, "limit", key], None, &file)?;
                }
                None => {}
            }
        }
        if !limit_remains && existing_limit.is_some() {
            text = edit(&text, &["providers", pid, "models", mid, "limit"], None, &file)?;
        }
        if model.disabled {
            text = edit(&text, &["providers", pid, "models", mid, "disabled"], Some(&Value::Bool(true)), &file)?;
        } else if existing_model.contains_key("disabled") {
            text = edit(&text, &["providers", pid, "models", mid, "disabled"], None, &file)?;
        }
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    // Prove the result reads back as what was asked before anything lands.
    let check = verify(&text, &file)?;
    let written = check
        .get("providers")
        .and_then(|providers| providers.get(pid))
        .and_then(Value::as_object);
    let reads_back = written.is_some_and(|provider| {
        let settings = provider.get("settings").and_then(Value::as_object);
        string_field(provider, "canonical") == effective_canonical.as_deref()
            && match &valid.account_label {
                None => true,
                Some(None) => !provider.contains_key("rallyAccountLabel"),
                Some(Some(label)) => string_field(provider, "rallyAccountLabel") == Some(label.as_str()),
            }
            && match &package_write {
                Some(package) => string_field(provider, "package") == Some(package.as_str()),
                None => !provider.contains_key("package"),
            }
            && match &valid.base_url {
                Some(base_url) => {
                    settings.is_some_and(|settings| {
                        string_field(settings, "baseURL") == Some(base_url.normalized.as_str())
                    })
                }
                None => settings.is_none_or(|settings| !settings.contains_key("baseURL")),
            }
            && settings.is_none_or(|settings| !settings.contains_key("apiKey"))
            && match provider.get("models").and_then(Value::as_object) {
                // A provider-only batch save may leave no `models` object at all.
                None => valid.batch && valid.models.is_empty(),
                Some(written_models) => {
                    valid.models.iter().all(|model| written_models.contains_key(&model.model_id))
                        && (!valid.batch
                            || !valid.replace_models
                            || written_models
                                .keys()
                                .all(|id| valid.models.iter().any(|model| &model.model_id == id)))
                }
            }
    });
    if !reads_back {
        return Err(failed(format!(
            "Refusing to write {}: the edited document does not read back with the saved provider/model",
            file.display()
        )));
    }

    // Credential first when a key is being set (or a legacy config key migrated): if the
    // config write then fails, the key is saved and a retry completes the save — the reverse
    // order could delete the only copy of a legacy key. Clearing happens after the config
    // lands, for the mirror-image reason.
    let key_to_store = match (&valid.api_key, &legacy_key) {
        (Some(key), _) => Some(key.clone()),
        (None, Some(legacy)) if !valid.clear_api_key => {
            match active_key(store, pid).await? {
                Some(_) => None, // a stored key already wins; the legacy one is just removed
                None => Some(legacy.clone()),
            }
        }
        _ => None,
    };
    if let Some(key) = &key_to_store {
        set_key(store, pid, key, effective_label.as_deref()).await?;
    }
    write_config(dir, &text).map_err(|error| {
        if key_to_store.is_some() {
            failed(format!(
                "The API key was saved, but the provider was not: {}",
                error_message(&error)
            ))
        } else {
            error
        }
    })?;
    if valid.clear_api_key {
        remove_keys(store, pid).await.map_err(|error| {
            failed(format!(
                "The model was saved, but clearing the saved API key failed: {}",
                error_message(&error)
            ))
        })?;
    } else if key_to_store.is_none() {
        // An account rename without a new key still renames its credential row.
        if let Some(Some(label)) = &valid.account_label {
            relabel_key(store, pid, label).await.map_err(|error| {
                failed(format!(
                    "The provider was saved, but renaming its saved API key failed: {}",
                    error_message(&error)
                ))
            })?;
        }
    }
    list(dir, store, env).await
}

/// The `message` of a typed error, for composing partial-failure reports.
fn error_message(error: &ApiError) -> String {
    match error {
        ApiError::Typed { body, .. } => body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown error")
            .to_string(),
        other => other.to_string(),
    }
}

pub async fn delete(
    dir: &Path,
    store: &dyn CredentialStore,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
    request: &CustomModelDeleteRequest,
) -> Result<Vec<CustomProviderInfo>, ApiError> {
    let provider_id = validate_provider_id(&request.provider_id)?;
    let model_id = validate_model_id("modelId", &request.model_id)?;
    let _guard = WRITE_LOCK.lock().await;
    let file = dir.join(FILE);
    let doc = read_config(dir)?;
    let providers = providers_of(&doc.root, &file)?;
    let Some(provider) = providers.get(&provider_id).and_then(Value::as_object) else {
        return Err(not_found(format!("provider \"{provider_id}\" does not exist in {}", file.display())));
    };
    let models = provider.get("models").and_then(Value::as_object);
    if !models.is_some_and(|models| models.contains_key(&model_id)) {
        return Err(not_found(format!(
            "model \"{model_id}\" does not exist on provider \"{provider_id}\""
        )));
    }
    // Removing the last model removes the provider (and, below, its saved key).
    let last_model = models.is_some_and(|models| models.len() == 1);
    let mut text = if last_model {
        edit(&doc.text, &["providers", &provider_id], None, &file)?
    } else {
        edit(&doc.text, &["providers", &provider_id, "models", &model_id], None, &file)?
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let check = verify(&text, &file)?;
    let gone = check
        .get("providers")
        .and_then(|providers| providers.get(&provider_id))
        .is_none_or(|provider| {
            provider
                .get("models")
                .and_then(Value::as_object)
                .is_none_or(|models| !models.contains_key(&model_id))
        });
    if !gone {
        return Err(failed(format!(
            "Refusing to write {}: the edited document still contains the deleted model",
            file.display()
        )));
    }
    write_config(dir, &text)?;
    if last_model {
        remove_keys(store, &provider_id).await.map_err(|error| {
            failed(format!(
                "The provider was removed, but removing its saved API key failed: {}",
                error_message(&error)
            ))
        })?;
    }
    list(dir, store, env).await
}

/// Remove a whole provider entry (one account) and its stored keys.
pub async fn delete_provider(
    dir: &Path,
    store: &dyn CredentialStore,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
    request: &CustomProviderDeleteRequest,
) -> Result<Vec<CustomProviderInfo>, ApiError> {
    let provider_id = validate_provider_id(&request.provider_id)?;
    let _guard = WRITE_LOCK.lock().await;
    let file = dir.join(FILE);
    let doc = read_config(dir)?;
    let providers = providers_of(&doc.root, &file)?;
    if !providers.contains_key(&provider_id) {
        return Err(not_found(format!("provider \"{provider_id}\" does not exist in {}", file.display())));
    }
    let mut text = edit(&doc.text, &["providers", &provider_id], None, &file)?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let check = verify(&text, &file)?;
    let gone = check
        .get("providers")
        .and_then(Value::as_object)
        .is_none_or(|providers| !providers.contains_key(&provider_id));
    if !gone {
        return Err(failed(format!(
            "Refusing to write {}: the edited document still contains the deleted provider",
            file.display()
        )));
    }
    write_config(dir, &text)?;
    remove_keys(store, &provider_id).await.map_err(|error| {
        failed(format!(
            "The provider was removed, but removing its saved API key failed: {}",
            error_message(&error)
        ))
    })?;
    list(dir, store, env).await
}

// ---------------------------------------------------------------------------
// Provider catalog: the models.dev snapshots, projected for the Add-model picker
// ---------------------------------------------------------------------------

/// Project the catalog snapshots onto the wire type: every provider and model, with the
/// catalog defaults an account inherits. `base_url` is the provider's own
/// `settings.baseURL`, else the first model that declares one (some providers only carry
/// the endpoint per model).
fn project_catalog(snapshots: &[rally_ai::catalog::Snapshot]) -> Vec<ProviderCatalogProvider> {
    let settings_base_url = |settings: &Option<rally_ai::json::Object>| {
        settings
            .as_ref()
            .and_then(|settings| settings.get("baseURL"))
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .map(str::to_string)
    };
    snapshots
        .iter()
        .map(|snapshot| {
            let info = &snapshot.info;
            ProviderCatalogProvider {
                provider_id: info.id.clone(),
                name: info.name.clone(),
                base_url: settings_base_url(&info.settings)
                    .or_else(|| snapshot.models.iter().find_map(|model| settings_base_url(&model.settings))),
                package: (!info.package.is_empty()).then(|| info.package.clone()),
                env: snapshot.environment.clone(),
                models: snapshot
                    .models
                    .iter()
                    .map(|model| ProviderCatalogModel {
                        model_id: model.id.clone(),
                        name: model.name.clone(),
                        context: u64::try_from(model.limit.context).ok().filter(|v| *v > 0),
                        output: u64::try_from(model.limit.output).ok().filter(|v| *v > 0),
                        tools: model.capabilities.tools,
                        image_input: model.capabilities.input.iter().any(|m| m == "image"),
                        image_output: model.capabilities.output.iter().any(|m| m == "image")
                            || model.kind.as_deref() == Some("image"),
                        disabled: !model.enabled,
                    })
                    .collect(),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Connection test: `GET {baseUrl}/models`
// ---------------------------------------------------------------------------

/// Cloud metadata / link-local destinations the probe refuses, even though localhost and LAN
/// endpoints are legitimate custom providers. The owner types the URL, so this is
/// defence-in-depth against a pasted or tricked-in metadata address, not a sandbox.
fn blocked_ip(ip: std::net::IpAddr) -> bool {
    use std::net::IpAddr;
    match ip {
        IpAddr::V4(v4) => {
            v4.is_link_local() // 169.254.0.0/16, incl. 169.254.169.254
                || v4.octets() == [100, 100, 100, 200] // Alibaba metadata (CGNAT range otherwise allowed)
        }
        IpAddr::V6(v6) => {
            (v6.segments()[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || v6 == "fd00:ec2::254".parse::<std::net::Ipv6Addr>().unwrap()
                || v6.to_ipv4_mapped().is_some_and(|v4| blocked_ip(IpAddr::V4(v4)))
        }
    }
}

fn blocked_host(host: &str) -> bool {
    matches!(
        host,
        "metadata.google.internal" | "metadata.google" | "instance-data" | "instance-data-compute"
    ) || host.parse::<std::net::IpAddr>().is_ok_and(blocked_ip)
}

/// Resolve a hostname and refuse when it points at a blocked address. Literal IPs and
/// localhost skip DNS. When a proxy is configured the proxy resolves names, so the check is
/// skipped rather than failing a probe the proxy could have served. Residual gap: the HTTP
/// client re-resolves, so a hostile DNS answer could still change between check and connect
/// (TOCTOU); pinning the checked addresses would break proxy/happy-eyeballs behaviour.
async fn check_resolved(base: &BaseUrl) -> Result<(), ApiError> {
    if blocked_host(&base.host) {
        return Err(invalid("baseUrl: that host is a cloud metadata or link-local address; refusing to probe it"));
    }
    if base.host.parse::<std::net::IpAddr>().is_ok()
        || base.host == "localhost"
        || base.host.ends_with(".localhost")
    {
        return Ok(());
    }
    let proxied = ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()));
    if proxied {
        return Ok(());
    }
    let lookup = tokio::net::lookup_host((base.host.as_str(), base.effective_port()));
    match tokio::time::timeout(Duration::from_secs(3), lookup).await {
        Ok(Ok(addrs)) => {
            let addrs: Vec<_> = addrs.collect();
            if addrs.iter().any(|addr| blocked_ip(addr.ip())) {
                return Err(invalid(
                    "baseUrl: that host resolves to a cloud metadata or link-local address; refusing to probe it",
                ));
            }
            if addrs.is_empty() {
                return Err(invalid(format!("baseUrl: could not resolve host \"{}\"", base.host)));
            }
            Ok(())
        }
        _ => Err(invalid(format!("baseUrl: could not resolve host \"{}\"", base.host))),
    }
}

/// Resolve a redirect `Location` against the current request, same origin only. Returns the
/// next path+query, or `None` when the redirect leaves the origin (never followed: the
/// Authorization header must not travel to another host).
fn redirect_target(base: &BaseUrl, current_path: &str, location: &str) -> Option<String> {
    let location = location.trim();
    if location.is_empty()
        || location.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return None;
    }
    let location = location.split('#').next().unwrap_or_default();
    if let Some(rest) = location.strip_prefix("//") {
        return redirect_target(base, current_path, &format!("{}://{rest}", base.scheme));
    }
    if location.contains("://") {
        let (scheme, rest) = location.split_once("://")?;
        if !scheme.eq_ignore_ascii_case(&base.scheme) {
            return None;
        }
        let (authority, path) = match rest.find(['/', '?']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        if authority.contains('@') {
            return None;
        }
        let (_, authority_host, port) = parse_authority(authority)?;
        let same = authority_host == base.authority_host
            && port.unwrap_or(if base.scheme == "https" { 443 } else { 80 }) == base.effective_port();
        if !same {
            return None;
        }
        return Some(if path.starts_with('?') { format!("/{path}") } else { path.to_string() });
    }
    if location.starts_with('/') {
        return Some(location.to_string());
    }
    // Relative to the current path's directory.
    let directory = current_path.rsplit_once('/').map(|(dir, _)| dir).unwrap_or_default();
    Some(format!("{directory}/{location}"))
}

/// Models from an OpenAI-style `/models` body (`{"data": [{"id": …, "name": …}]}`; a bare
/// array is also accepted, as are bare string entries). `None` when the body is not that
/// shape. Entries without a usable id are skipped; the display name comes from `name`, else
/// `display_name`.
fn discovered_models(body: &[u8]) -> Option<Vec<DiscoveredModel>> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let items = match &value {
        Value::Object(map) => map.get("data")?.as_array()?,
        Value::Array(items) => items,
        _ => return None,
    };
    Some(
        items
            .iter()
            .filter_map(|item| match item {
                Value::Object(map) => {
                    let model_id = map.get("id").and_then(Value::as_str).filter(|id| !id.is_empty())?;
                    let name = ["name", "display_name"]
                        .iter()
                        .find_map(|key| map.get(*key).and_then(Value::as_str))
                        .filter(|name| !name.is_empty())
                        .map(str::to_string);
                    Some(DiscoveredModel { model_id: model_id.to_string(), name })
                }
                Value::String(id) if !id.is_empty() => {
                    Some(DiscoveredModel { model_id: id.clone(), name: None })
                }
                _ => None,
            })
            .take(10_000)
            .collect(),
    )
}

fn probe_result(
    ok: bool,
    status: u16,
    message: String,
    model_found: Option<bool>,
    models: Vec<DiscoveredModel>,
) -> CustomModelTestResult {
    CustomModelTestResult { ok, status, message, model_found, models }
}

pub async fn test(
    dir: &Path,
    store: &dyn CredentialStore,
    env: &(dyn Fn(&str) -> Option<String> + Sync),
    request: &CustomModelTestRequest,
) -> Result<CustomModelTestResult, ApiError> {
    let base = parse_base_url(&request.base_url)?;
    let provider_id = match &request.provider_id {
        Some(id) if !id.trim().is_empty() => Some(validate_provider_id(id)?),
        _ => None,
    };
    let model_id = match &request.model_id {
        Some(id) if !id.trim().is_empty() => Some(validate_model_id("modelId", id)?),
        _ => None,
    };
    // Key: the freshly typed one wins; otherwise the saved key for the provider (stored
    // credential, then `env`, then a legacy `settings.apiKey`). The key is only ever sent to
    // the base URL the owner typed, as a bearer header, and never appears in the result.
    let mut key = validate_api_key(&request.api_key)?;
    if key.is_none() {
        if let Some(provider_id) = &provider_id {
            if let Some((_, saved)) = active_key(store, provider_id).await? {
                key = Some(saved);
            } else if let Ok(doc) = read_config(dir) {
                if let Some(provider) = doc
                    .root
                    .get("providers")
                    .and_then(|providers| providers.get(provider_id))
                    .and_then(Value::as_object)
                {
                    key = provider
                        .get("env")
                        .and_then(Value::as_array)
                        .and_then(|names| {
                            names
                                .iter()
                                .filter_map(Value::as_str)
                                .find_map(|name| env(name).filter(|v| !v.trim().is_empty()))
                        })
                        .or_else(|| {
                            provider
                                .get("settings")
                                .and_then(Value::as_object)
                                .and_then(|settings| string_field(settings, "apiKey"))
                                .map(str::to_string)
                        });
                }
            }
        }
    }
    check_resolved(&base).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("rally-custom-models-test")
        .build()
        .map_err(|_| failed("Could not build the HTTP client for the connection test"))?;

    let mut path = base.models_path();
    let mut redirects = 0;
    loop {
        let url = format!("{}{}", base.origin(), path);
        let mut probe = client.get(&url).header(reqwest::header::ACCEPT, "application/json");
        if let Some(key) = &key {
            probe = probe.bearer_auth(key);
        }
        let mut response = match probe.send().await {
            Ok(response) => response,
            Err(error) => {
                let message = if error.is_timeout() {
                    format!("Timed out reaching {} — check the base URL and that the server is up", base.host)
                } else if error.is_connect() {
                    format!(
                        "Could not connect to {} — check the base URL, port and that the server is up",
                        base.host
                    )
                } else {
                    format!("Could not reach {} — the request failed before a response arrived", base.host)
                };
                return Ok(probe_result(false, 0, message, None, Vec::new()));
            }
        };
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            match location.as_deref().and_then(|loc| redirect_target(&base, &path, loc)) {
                Some(next) if redirects < 3 => {
                    redirects += 1;
                    path = next;
                    continue;
                }
                _ => {
                    return Ok(probe_result(
                        false,
                        status,
                        "The endpoint redirected to a different host (or too many times); \
                         redirects are not followed with your API key — use the final base URL"
                            .to_string(),
                        None,
                        Vec::new(),
                    ));
                }
            }
        }
        // Cap the body: a model list is small, and the body is never echoed back.
        let mut body: Vec<u8> = Vec::new();
        let mut truncated = false;
        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if body.len() + chunk.len() > 1_048_576 {
                        truncated = true;
                        break;
                    }
                    body.extend_from_slice(&chunk);
                }
                Ok(None) => break,
                Err(_) => {
                    return Ok(probe_result(
                        false,
                        status,
                        format!("{} answered {status} but the response could not be read", base.host),
                        None,
                        Vec::new(),
                    ));
                }
            }
        }
        if !(200..300).contains(&status) {
            let message = match status {
                401 | 403 => format!(
                    "{} answered {status}: the API key was rejected (or is missing)",
                    base.host
                ),
                404 => format!(
                    "{} answered 404 for /models — check the base URL (many providers need a /v1 suffix)",
                    base.host
                ),
                429 => format!("{} answered 429: rate limited; the endpoint is reachable", base.host),
                _ => format!("{} answered {status} for /models", base.host),
            };
            return Ok(probe_result(false, status, message, None, Vec::new()));
        }
        if truncated {
            return Ok(probe_result(
                false,
                status,
                format!("{} answered {status} with an oversized model list", base.host),
                None,
                Vec::new(),
            ));
        }
        return Ok(match discovered_models(&body) {
            Some(models) => {
                let model_found =
                    model_id.as_ref().map(|wanted| models.iter().any(|model| &model.model_id == wanted));
                let message = match (&model_id, model_found) {
                    (Some(wanted), Some(true)) => {
                        format!("Connected — {} lists {} model(s), including \"{wanted}\"", base.host, models.len())
                    }
                    (Some(wanted), Some(false)) => format!(
                        "Connected — {} lists {} model(s), but \"{wanted}\" is not among them",
                        base.host,
                        models.len()
                    ),
                    _ => format!("Connected — {} lists {} model(s)", base.host, models.len()),
                };
                probe_result(true, status, message, model_found, models)
            }
            None => probe_result(
                false,
                status,
                format!(
                    "{} answered {status}, but /models did not return an OpenAI-style model list — \
                     check the base URL (many providers need a /v1 suffix)",
                    base.host
                ),
                None,
                Vec::new(),
            ),
        });
    }
}

// ---------------------------------------------------------------------------
// Engine glue + delegating RallyApi wrapper
// ---------------------------------------------------------------------------

fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

impl Engine {
    fn custom_models_dir(&self) -> PathBuf {
        self.app.global.config.clone()
    }

    /// Reload every loaded location so the new provider/model is usable immediately (the
    /// config watcher would also catch the file change; this makes it synchronous with the
    /// save). Best-effort: a reload failure is logged, the save itself already landed.
    async fn reload_locations(&self) {
        for key in self.locations.keys() {
            match &self.runner {
                Some(runner) => {
                    if let Err(error) = runner.reload_location(&key).await {
                        tracing::warn!(location = key, error = %error, "custom-models configuration reload failed");
                    }
                }
                None => self.locations.forget(&key),
            }
        }
    }

    pub(crate) async fn custom_models_list(&self) -> Result<Vec<CustomProviderInfo>, ApiError> {
        list(&self.custom_models_dir(), &*self.models().credential_store(), &process_env).await
    }

    pub(crate) async fn provider_catalog(&self) -> Result<Vec<ProviderCatalogProvider>, ApiError> {
        let snapshots = self
            .models()
            .models_dev
            .get()
            .await
            .map_err(|error| failed(format!("Could not load the provider catalog: {error}")))?;
        Ok(project_catalog(&snapshots))
    }

    pub(crate) async fn custom_models_test(
        &self,
        request: CustomModelTestRequest,
    ) -> Result<CustomModelTestResult, ApiError> {
        test(&self.custom_models_dir(), &*self.models().credential_store(), &process_env, &request).await
    }

    pub(crate) async fn custom_models_save(
        &self,
        request: CustomModelSaveRequest,
    ) -> Result<Vec<CustomProviderInfo>, ApiError> {
        let providers =
            save(&self.custom_models_dir(), &*self.models().credential_store(), &process_env, &request).await?;
        self.reload_locations().await;
        Ok(providers)
    }

    pub(crate) async fn custom_models_delete(
        &self,
        request: CustomModelDeleteRequest,
    ) -> Result<Vec<CustomProviderInfo>, ApiError> {
        let providers =
            delete(&self.custom_models_dir(), &*self.models().credential_store(), &process_env, &request).await?;
        self.reload_locations().await;
        Ok(providers)
    }

    pub(crate) async fn custom_models_delete_provider(
        &self,
        request: CustomProviderDeleteRequest,
    ) -> Result<Vec<CustomProviderInfo>, ApiError> {
        let providers = delete_provider(
            &self.custom_models_dir(),
            &*self.models().credential_store(),
            &process_env,
            &request,
        )
        .await?;
        self.reload_locations().await;
        Ok(providers)
    }
}

/// The registered `RallyApi`: delegates everything to the engine's own impl
/// (`rally_import.rs`) except the custom-models operations, which live here. See the module
/// doc for why this wrapper exists.
pub struct CustomModelsApi {
    engine: Arc<Engine>,
}

impl CustomModelsApi {
    pub fn new(engine: Arc<Engine>) -> Self {
        Self { engine }
    }
}

#[async_trait]
impl rally_server::RallyApi for CustomModelsApi {
    async fn import_sources(&self) -> Result<Vec<rally_server::ImportSource>, String> {
        rally_server::RallyApi::import_sources(&*self.engine).await
    }
    async fn import_run(&self, source: &str) -> Result<rally_server::ImportSummary, String> {
        rally_server::RallyApi::import_run(&*self.engine, source).await
    }
    async fn usage_records(
        &self,
        from: Option<i64>,
        to: i64,
    ) -> Result<Vec<rally_server::UsageRecordRow>, String> {
        rally_server::RallyApi::usage_records(&*self.engine, from, to).await
    }
    async fn provider_health(&self) -> Result<rally_server::ProviderHealth, ApiError> {
        rally_server::RallyApi::provider_health(&*self.engine).await
    }
    async fn provider_health_action(
        &self,
        request: rally_server::ProviderHealthActionRequest,
    ) -> Result<rally_server::ProviderHealthActionOutcome, ApiError> {
        rally_server::RallyApi::provider_health_action(&*self.engine, request).await
    }
    async fn local_presets(&self) -> Result<rally_server::rally_api::LocalPresetsState, ApiError> {
        rally_server::RallyApi::local_presets(&*self.engine).await
    }
    async fn local_preset_save(
        &self,
        request: rally_server::rally_api::LocalPresetSaveRequest,
    ) -> Result<rally_server::rally_api::LocalPresetsState, ApiError> {
        rally_server::RallyApi::local_preset_save(&*self.engine, request).await
    }
    async fn local_preset_delete(&self, id: &str) -> Result<rally_server::rally_api::LocalPresetsState, ApiError> {
        rally_server::RallyApi::local_preset_delete(&*self.engine, id).await
    }
    async fn local_preset_apply(
        &self,
        request: rally_server::rally_api::LocalPresetApplyRequest,
    ) -> Result<rally_server::rally_api::LocalPresetsState, ApiError> {
        rally_server::RallyApi::local_preset_apply(&*self.engine, request).await
    }
    async fn local_preset_revert(&self) -> Result<rally_server::rally_api::LocalPresetsState, ApiError> {
        rally_server::RallyApi::local_preset_revert(&*self.engine).await
    }
    async fn local_preset_probe(
        &self,
        request: rally_server::rally_api::LocalPresetProbeRequest,
    ) -> Result<rally_server::rally_api::LocalPresetProbeResult, ApiError> {
        rally_server::RallyApi::local_preset_probe(&*self.engine, request).await
    }
    async fn factory_snapshot(&self) -> Result<rally_server::rally_api::FactorySnapshot, String> {
        rally_server::RallyApi::factory_snapshot(&*self.engine).await
    }
    async fn create_project(
        &self,
        request: rally_server::ProjectCreateRequest,
    ) -> Result<rally_server::ProjectCreateOutcome, ApiError> {
        rally_server::RallyApi::create_project(&*self.engine, request).await
    }
    async fn delete_project(
        &self,
        id: &str,
        request: rally_server::ProjectDeleteRequest,
    ) -> Result<rally_server::ProjectDeleteOutcome, ApiError> {
        rally_server::RallyApi::delete_project(&*self.engine, id, request).await
    }
    async fn list_environments(&self) -> Result<Vec<rally_server::EnvironmentInfo>, ApiError> {
        rally_server::RallyApi::list_environments(&*self.engine).await
    }
    async fn create_environment(
        &self,
        request: rally_server::rally_api::EnvironmentCreateRequest,
    ) -> Result<rally_server::rally_api::EnvironmentCreateOutcome, ApiError> {
        rally_server::RallyApi::create_environment(&*self.engine, request).await
    }
    async fn delete_environment(&self, name: &str) -> Result<(), ApiError> {
        rally_server::RallyApi::delete_environment(&*self.engine, name).await
    }
    async fn sandbox_status(&self) -> Result<rally_server::SandboxStatus, ApiError> {
        rally_server::RallyApi::sandbox_status(&*self.engine).await
    }
    async fn sandbox_update(
        &self,
        request: rally_server::SandboxUpdateRequest,
    ) -> Result<rally_server::SandboxStatus, ApiError> {
        rally_server::RallyApi::sandbox_update(&*self.engine, request).await
    }
    async fn sandbox_denials(&self) -> Result<Vec<rally_server::rally_api::SandboxDenial>, ApiError> {
        rally_server::RallyApi::sandbox_denials(&*self.engine).await
    }
    async fn sandbox_denial_resolve(
        &self,
        id: &str,
        request: rally_server::rally_api::SandboxDenialResolveRequest,
    ) -> Result<rally_server::rally_api::SandboxDenialResolveOutcome, ApiError> {
        rally_server::RallyApi::sandbox_denial_resolve(&*self.engine, id, request).await
    }
    async fn extensions_get(&self) -> Result<rally_server::ExtensionsState, ApiError> {
        rally_server::RallyApi::extensions_get(&*self.engine).await
    }
    async fn extensions_update(
        &self,
        request: rally_server::ExtensionsUpdateRequest,
    ) -> Result<rally_server::ExtensionsUpdateOutcome, ApiError> {
        rally_server::RallyApi::extensions_update(&*self.engine, request).await
    }
    async fn memory_vault_status(
        &self,
        path: &str,
    ) -> Result<rally_server::rally_api::MemoryVaultStatus, ApiError> {
        rally_server::RallyApi::memory_vault_status(&*self.engine, path).await
    }
    async fn memory_config(&self) -> Result<rally_server::rally_api::MemoryConfig, ApiError> {
        rally_server::RallyApi::memory_config(&*self.engine).await
    }
    async fn memory_config_update(
        &self,
        config: rally_server::rally_api::MemoryConfig,
    ) -> Result<rally_server::rally_api::MemoryConfig, ApiError> {
        rally_server::RallyApi::memory_config_update(&*self.engine, config).await
    }
    async fn memory_search(
        &self,
        request: rally_server::rally_api::MemorySearchRequest,
    ) -> Result<rally_server::rally_api::MemorySearchResult, ApiError> {
        rally_server::RallyApi::memory_search(&*self.engine, request).await
    }
    async fn memory_proposals(&self) -> Result<rally_server::rally_api::MemoryQueue, ApiError> {
        rally_server::RallyApi::memory_proposals(&*self.engine).await
    }
    async fn memory_proposal_create(
        &self,
        input: rally_server::rally_api::MemoryProposalInput,
    ) -> Result<rally_server::rally_api::MemoryProposal, ApiError> {
        rally_server::RallyApi::memory_proposal_create(&*self.engine, input).await
    }
    async fn memory_proposal_decide(
        &self,
        id: &str,
        request: rally_server::rally_api::MemoryDecisionRequest,
    ) -> Result<rally_server::rally_api::MemoryProposal, ApiError> {
        rally_server::RallyApi::memory_proposal_decide(&*self.engine, id, request).await
    }
    async fn memory_session_end(
        &self,
        request: rally_server::rally_api::MemorySessionEndRequest,
    ) -> Result<rally_server::rally_api::MemorySessionEndResult, ApiError> {
        rally_server::RallyApi::memory_session_end(&*self.engine, request).await
    }
    async fn scheduler_list(&self) -> Result<rally_server::SchedulerList, ApiError> { rally_server::RallyApi::scheduler_list(&*self.engine).await }
    async fn scheduler_create(&self, body: serde_json::Value) -> Result<serde_json::Value, ApiError> { rally_server::RallyApi::scheduler_create(&*self.engine, body).await }
    async fn scheduler_update(&self, id: &str, body: serde_json::Value) -> Result<serde_json::Value, ApiError> { rally_server::RallyApi::scheduler_update(&*self.engine, id, body).await }
    async fn scheduler_pause(&self, id: &str) -> Result<serde_json::Value, ApiError> { rally_server::RallyApi::scheduler_pause(&*self.engine, id).await }
    async fn scheduler_resume(&self, id: &str) -> Result<serde_json::Value, ApiError> { rally_server::RallyApi::scheduler_resume(&*self.engine, id).await }
    async fn scheduler_run(&self, id: &str) -> Result<serde_json::Value, ApiError> { rally_server::RallyApi::scheduler_run(&*self.engine, id).await }
    async fn scheduler_history(&self, id: &str) -> Result<Vec<serde_json::Value>, ApiError> { rally_server::RallyApi::scheduler_history(&*self.engine, id).await }
    async fn scheduler_delete(&self, id: &str) -> Result<(), ApiError> { rally_server::RallyApi::scheduler_delete(&*self.engine, id).await }
    async fn custom_models_list(&self) -> Result<Vec<CustomProviderInfo>, ApiError> {
        self.engine.custom_models_list().await
    }
    async fn provider_catalog(&self) -> Result<Vec<ProviderCatalogProvider>, ApiError> {
        self.engine.provider_catalog().await
    }
    async fn custom_models_test(
        &self,
        request: CustomModelTestRequest,
    ) -> Result<CustomModelTestResult, ApiError> {
        self.engine.custom_models_test(request).await
    }
    async fn custom_models_save(
        &self,
        request: CustomModelSaveRequest,
    ) -> Result<Vec<CustomProviderInfo>, ApiError> {
        self.engine.custom_models_save(request).await
    }
    async fn custom_models_delete(
        &self,
        request: CustomModelDeleteRequest,
    ) -> Result<Vec<CustomProviderInfo>, ApiError> {
        self.engine.custom_models_delete(request).await
    }
    async fn custom_models_delete_provider(
        &self,
        request: CustomProviderDeleteRequest,
    ) -> Result<Vec<CustomProviderInfo>, ApiError> {
        self.engine.custom_models_delete_provider(request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_ai::credentials::MemoryCredentialStore;
    use std::sync::Mutex as StdMutex;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn save_request() -> CustomModelSaveRequest {
        CustomModelSaveRequest {
            provider_id: "acme".into(),
            provider_name: "Acme".into(),
            base_url: "https://api.acme.example/v1".into(),
            api_key: None,
            clear_api_key: None,
            model_id: "acme-1".into(),
            original_model_id: None,
            name: "Acme One".into(),
            context: Some(128_000),
            output: Some(8_192),
            tools: true,
            image_input: true,
            image_output: false,
            disabled: false,
            canonical_provider_id: None,
            account_label: None,
            package: None,
            models: None,
            replace_models: false,
        }
    }

    fn batch_model(model_id: &str) -> rally_server::rally_api::CustomModelInput {
        rally_server::rally_api::CustomModelInput {
            model_id: model_id.into(),
            name: Some(format!("{model_id} name")),
            context: Some(200_000),
            output: Some(32_000),
            ..Default::default()
        }
    }

    /// An account batch save: canonical catalog provider, empty base URL (inherit), a label,
    /// a key, and the listed models with replace semantics.
    fn account_request(provider_id: &str, label: &str, key: &str, models: Vec<&str>) -> CustomModelSaveRequest {
        CustomModelSaveRequest {
            provider_id: provider_id.into(),
            provider_name: format!("Acme ({label})"),
            base_url: String::new(),
            api_key: Some(key.into()),
            canonical_provider_id: Some("acme".into()),
            account_label: Some(label.into()),
            models: Some(models.iter().map(|id| batch_model(id)).collect()),
            replace_models: true,
            ..save_request()
        }
    }

    fn read(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(FILE)).unwrap()
    }

    #[tokio::test]
    async fn save_creates_provider_model_and_credential_without_writing_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let mut request = save_request();
        request.api_key = Some("sk-secret-123".into());
        let providers = save(dir.path(), &*store, &no_env, &request).await.unwrap();
        assert_eq!(providers.len(), 1);
        let provider = &providers[0];
        assert_eq!(provider.provider_id, "acme");
        assert_eq!(provider.provider_name, "Acme");
        assert_eq!(provider.base_url, "https://api.acme.example/v1");
        assert!(provider.has_api_key);
        assert_eq!(provider.models.len(), 1);
        let model = &provider.models[0];
        assert_eq!(model.model_id, "acme-1");
        assert_eq!(model.name, "Acme One");
        assert_eq!(model.context, Some(128_000));
        assert_eq!(model.output, Some(8_192));
        assert!(model.tools && model.image_input && !model.image_output && !model.disabled);

        let text = read(dir.path());
        assert!(text.contains(PACKAGE), "{text}");
        assert!(text.contains("\"baseURL\": \"https://api.acme.example/v1\""), "{text}");
        assert!(!text.contains("sk-secret-123"), "the key must never reach the config file: {text}");
        assert!(!text.contains("apiKey"), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let (_, key) = active_key(&*store, "acme").await.unwrap().expect("stored key");
        assert_eq!(key, "sk-secret-123");
        // The written config decodes through the real catalog config parser.
        let root: Value = serde_json::from_str(&text).unwrap();
        let parsed = rally_ai::catalog::config::parse_providers(root.get("providers").unwrap());
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].1.package.as_deref(), Some(PACKAGE));
    }

    #[tokio::test]
    async fn save_preserves_comments_other_keys_and_migrates_legacy_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            r#"{
  // owner comment
  "$schema": "https://opencode.ai/config.json",
  "model": "acme/acme-1",
  "providers": {
    "acme": {
      "name": "Old Acme",
      "env": ["ACME_API_KEY"],
      "headers": { "x-team": "core" },
      "settings": { "baseURL": "https://old.example/v1", "apiKey": "sk-legacy", "timeout": 5000 },
      "models": {
        "acme-1": { "name": "Old", "cost": { "input": 1, "output": 2 }, "custom": true }
      }
    },
    "other": { "name": "Other", "models": {} }
  }
}
"#,
        )
        .unwrap();
        let store = MemoryCredentialStore::shared();
        let providers = save(dir.path(), &*store, &no_env, &save_request()).await.unwrap();
        assert_eq!(providers.len(), 2);
        let text = read(dir.path());
        assert!(text.contains("// owner comment"), "{text}");
        assert!(text.contains("\"model\": \"acme/acme-1\""), "{text}");
        assert!(text.contains("\"x-team\": \"core\""), "{text}");
        assert!(text.contains("ACME_API_KEY"), "{text}");
        assert!(text.contains("\"timeout\": 5000"), "{text}");
        assert!(text.contains("\"custom\": true"), "{text}");
        assert!(text.contains("\"other\""), "{text}");
        assert!(!text.contains("sk-legacy"), "legacy key removed from config: {text}");
        assert!(!text.contains("apiKey"), "{text}");
        let (_, key) = active_key(&*store, "acme").await.unwrap().expect("migrated key");
        assert_eq!(key, "sk-legacy");
        assert!(providers[0].has_api_key);
    }

    #[tokio::test]
    async fn edit_in_place_rename_and_rename_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        save(dir.path(), &*store, &no_env, &save_request()).await.unwrap();
        // Edit in place: no originalModelId, same id — an upsert, not a duplicate error.
        let mut edit = save_request();
        edit.name = "Renamed Display".into();
        edit.context = None;
        let providers = save(dir.path(), &*store, &no_env, &edit).await.unwrap();
        assert_eq!(providers[0].models[0].name, "Renamed Display");
        assert_eq!(providers[0].models[0].context, None);
        // A second model, then a rename onto it conflicts.
        let mut second = save_request();
        second.model_id = "acme-2".into();
        save(dir.path(), &*store, &no_env, &second).await.unwrap();
        let mut rename = save_request();
        rename.model_id = "acme-2".into();
        rename.original_model_id = Some("acme-1".into());
        let error = save(dir.path(), &*store, &no_env, &rename).await.unwrap_err();
        assert_eq!(error.status(), StatusCode::CONFLICT);
        // A free rename works and keeps the model count.
        rename.model_id = "acme-1-pro".into();
        let providers = save(dir.path(), &*store, &no_env, &rename).await.unwrap();
        let ids: Vec<&str> = providers[0].models.iter().map(|m| m.model_id.as_str()).collect();
        assert!(ids.contains(&"acme-1-pro") && ids.contains(&"acme-2") && !ids.contains(&"acme-1"), "{ids:?}");
        // Renaming a model that does not exist is a 404.
        rename.original_model_id = Some("nope".into());
        rename.model_id = "acme-3".into();
        let error = save(dir.path(), &*store, &no_env, &rename).await.unwrap_err();
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn blank_key_keeps_saved_key_and_clear_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let mut request = save_request();
        request.api_key = Some("sk-one".into());
        save(dir.path(), &*store, &no_env, &request).await.unwrap();
        // Blank keeps.
        let providers = save(dir.path(), &*store, &no_env, &save_request()).await.unwrap();
        assert!(providers[0].has_api_key);
        // A typed key replaces the active credential in place.
        request.api_key = Some("sk-two".into());
        save(dir.path(), &*store, &no_env, &request).await.unwrap();
        assert_eq!(active_key(&*store, "acme").await.unwrap().unwrap().1, "sk-two");
        assert_eq!(store.list("acme").await.unwrap().len(), 1);
        // Clear removes it.
        let mut clear = save_request();
        clear.clear_api_key = Some(true);
        let providers = save(dir.path(), &*store, &no_env, &clear).await.unwrap();
        assert!(!providers[0].has_api_key);
        assert!(active_key(&*store, "acme").await.unwrap().is_none());
        // Both at once is refused and persists nothing.
        clear.api_key = Some("sk-three".into());
        let error = save(dir.path(), &*store, &no_env, &clear).await.unwrap_err();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
        assert!(active_key(&*store, "acme").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn delete_model_then_last_model_removes_provider_and_key() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let mut request = save_request();
        request.api_key = Some("sk-del".into());
        save(dir.path(), &*store, &no_env, &request).await.unwrap();
        let mut second = save_request();
        second.model_id = "acme-2".into();
        save(dir.path(), &*store, &no_env, &second).await.unwrap();

        let delete_req = |model: &str| CustomModelDeleteRequest {
            provider_id: "acme".into(),
            model_id: model.into(),
        };
        let providers = delete(dir.path(), &*store, &no_env, &delete_req("acme-2")).await.unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].models.len(), 1);
        assert!(providers[0].has_api_key, "key survives while the provider does");

        let providers = delete(dir.path(), &*store, &no_env, &delete_req("acme-1")).await.unwrap();
        assert!(providers.is_empty());
        assert!(!read(dir.path()).contains("\"acme\""));
        assert!(active_key(&*store, "acme").await.unwrap().is_none());

        let error = delete(dir.path(), &*store, &no_env, &delete_req("acme-1")).await.unwrap_err();
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn validation_refuses_bad_ids_urls_and_limits_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let cases: Vec<Box<dyn Fn(&mut CustomModelSaveRequest)>> = vec![
            Box::new(|r| r.provider_id = "bad id".into()),
            Box::new(|r| r.provider_id = "a/b".into()),
            Box::new(|r| r.base_url = "ftp://api.example/v1".into()),
            Box::new(|r| r.base_url = "api.example/v1".into()),
            Box::new(|r| r.base_url = "https://user:pass@api.example/v1".into()),
            Box::new(|r| r.base_url = "https://api.example/v1?key=1".into()),
            Box::new(|r| r.base_url = "https://api.example/v1#frag".into()),
            Box::new(|r| r.model_id = "has space".into()),
            Box::new(|r| r.context = Some(0)),
            Box::new(|r| {
                r.context = Some(100);
                r.output = Some(200);
            }),
            Box::new(|r| r.provider_name = "  ".into()),
        ];
        for mutate in cases {
            let mut request = save_request();
            mutate(&mut request);
            let error = save(dir.path(), &*store, &no_env, &request).await.unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{error}");
        }
        assert!(!dir.path().join(FILE).exists(), "a refused save writes nothing");
    }

    #[tokio::test]
    async fn list_applies_capability_defaults_and_env_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            r#"{"providers":{"local":{"name":"Local","env":["LOCAL_KEY"],"package":"@opencode/ai/providers/openai-compatible","settings":{"baseURL":"http://localhost:11434/v1"},"models":{"m1":{"name":"M1"},"img":{"name":"Img","type":"image"}}}}}"#,
        )
        .unwrap();
        let store = MemoryCredentialStore::shared();
        let env = |name: &str| (name == "LOCAL_KEY").then(|| "sk-env".to_string());
        let providers = list(dir.path(), &*store, &env).await.unwrap();
        assert!(providers[0].has_api_key);
        let m1 = &providers[0].models[0];
        assert!(m1.tools && m1.image_input && !m1.image_output && !m1.disabled);
        assert!(providers[0].models[1].image_output);
        // No key anywhere: hasApiKey is false, never an error.
        let providers = list(dir.path(), &*store, &no_env).await.unwrap();
        assert!(!providers[0].has_api_key);
    }

    #[tokio::test]
    async fn invalid_config_is_refused_untouched() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "{ not json").unwrap();
        let store = MemoryCredentialStore::shared();
        assert!(save(dir.path(), &*store, &no_env, &save_request()).await.is_err());
        assert_eq!(read(dir.path()), "{ not json");
        assert!(list(dir.path(), &*store, &no_env).await.is_err());
    }

    #[tokio::test]
    async fn image_output_writes_type_and_capabilities_and_toggles_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let mut request = save_request();
        request.image_output = true;
        request.tools = false;
        request.image_input = false;
        let providers = save(dir.path(), &*store, &no_env, &request).await.unwrap();
        let model = &providers[0].models[0];
        assert!(model.image_output && !model.tools && !model.image_input);
        let text = read(dir.path());
        assert!(text.contains("\"type\": \"image\""), "{text}");
        request.image_output = false;
        let providers = save(dir.path(), &*store, &no_env, &request).await.unwrap();
        assert!(!providers[0].models[0].image_output);
        assert!(!read(dir.path()).contains("\"type\": \"image\""));
    }

    #[test]
    fn base_url_normalization() {
        let base = parse_base_url("  HTTPS://Example.COM:8443/v1/// ").unwrap();
        assert_eq!(base.normalized, "https://example.com:8443/v1");
        assert_eq!(base.models_path(), "/v1/models");
        let base = parse_base_url("http://127.0.0.1:11434").unwrap();
        assert_eq!(base.normalized, "http://127.0.0.1:11434");
        let base = parse_base_url("http://[::1]:8080/v1").unwrap();
        assert_eq!(base.host, "::1");
        assert_eq!(base.origin(), "http://[::1]:8080");
    }

    /// A one-shot-per-connection mock HTTP server: queued (status, extra headers, body)
    /// responses, capturing request heads.
    async fn mock_server(
        responses: Vec<(u16, String, String)>,
    ) -> (String, Arc<StdMutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(StdMutex::new(Vec::new()));
        let queue = Arc::new(StdMutex::new(std::collections::VecDeque::from(responses)));
        let sink = captured.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let queue = queue.clone();
                let sink = sink.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        match socket.read(&mut chunk).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&chunk[..n]);
                                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    sink.lock().unwrap().push(String::from_utf8_lossy(&buf).to_string());
                    let (status, extra, body) = queue
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or((500, String::new(), "{}".into()));
                    let response = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n{extra}\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}/v1"), captured)
    }

    fn test_request(base_url: String) -> CustomModelTestRequest {
        CustomModelTestRequest {
            provider_id: None,
            base_url,
            api_key: Some("sk-probe".into()),
            model_id: Some("acme-1".into()),
        }
    }

    #[tokio::test]
    async fn probe_ok_reports_model_found_and_sends_bearer() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let (base, captured) = mock_server(vec![(
            200,
            String::new(),
            r#"{"data":[{"id":"acme-1","name":"Acme One"},{"id":"acme-2"}]}"#.into(),
        )])
        .await;
        let result = test(dir.path(), &*store, &no_env, &test_request(base)).await.unwrap();
        assert!(result.ok, "{result:?}");
        assert_eq!(result.status, 200);
        assert_eq!(result.model_found, Some(true));
        assert_eq!(result.models.len(), 2);
        assert_eq!(result.models[0].model_id, "acme-1");
        assert_eq!(result.models[0].name.as_deref(), Some("Acme One"));
        assert_eq!(result.models[1].name, None);
        let heads = captured.lock().unwrap();
        assert!(heads[0].starts_with("GET /v1/models"), "{}", heads[0]);
        assert!(heads[0].to_lowercase().contains("authorization: bearer sk-probe"), "{}", heads[0]);
        assert!(!result.message.contains("sk-probe"));
    }

    #[tokio::test]
    async fn probe_reuses_saved_key_and_sanitizes_auth_failure() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let mut request = save_request();
        request.api_key = Some("sk-saved".into());
        save(dir.path(), &*store, &no_env, &request).await.unwrap();
        // The endpoint echoes the key in its error body; the result must not.
        let (base, captured) =
            mock_server(vec![(401, String::new(), r#"{"error":"bad key sk-saved"}"#.into())]).await;
        let probe = CustomModelTestRequest {
            provider_id: Some("acme".into()),
            base_url: base,
            api_key: None,
            model_id: None,
        };
        let result = test(dir.path(), &*store, &no_env, &probe).await.unwrap();
        assert!(!result.ok);
        assert_eq!(result.status, 401);
        assert!(result.models.is_empty(), "a failed probe lists no models");
        assert!(!result.message.contains("sk-saved"), "{}", result.message);
        assert!(captured.lock().unwrap()[0].to_lowercase().contains("bearer sk-saved"));
    }

    #[tokio::test]
    async fn probe_follows_same_host_redirect_and_refuses_cross_host() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let (base, _) = mock_server(vec![
            (302, "location: /v1/models/\r\n".into(), String::new()),
            (200, String::new(), r#"{"data":[{"id":"acme-1"}]}"#.into()),
        ])
        .await;
        let result = test(dir.path(), &*store, &no_env, &test_request(base)).await.unwrap();
        assert!(result.ok, "{result:?}");

        let (base, captured) = mock_server(vec![(
            302,
            "location: http://127.0.0.1:9/v1/models\r\n".into(),
            String::new(),
        )])
        .await;
        let result = test(dir.path(), &*store, &no_env, &test_request(base)).await.unwrap();
        assert!(!result.ok);
        assert_eq!(result.status, 302);
        assert_eq!(captured.lock().unwrap().len(), 1, "the cross-host redirect is never followed");
    }

    #[tokio::test]
    async fn probe_refuses_metadata_and_link_local_but_allows_localhost() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        for url in [
            "http://169.254.169.254/latest/meta-data",
            "http://metadata.google.internal/computeMetadata/v1",
            "http://[fe80::1]:8080/v1",
            "http://100.100.100.200/latest/meta-data",
        ] {
            let error = test(dir.path(), &*store, &no_env, &test_request(url.into()))
                .await
                .unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{url}");
        }
        // Localhost/LAN are legitimate custom endpoints (connection refused here is a probe
        // result, not a refusal).
        let result = test(dir.path(), &*store, &no_env, &test_request("http://127.0.0.1:9/v1".into()))
            .await
            .unwrap();
        assert!(!result.ok);
        assert_eq!(result.status, 0);
    }
    #[tokio::test]
    async fn batch_canonical_accounts_are_distinct_and_inherit() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let one = account_request("acme-account-1", "Account 1", "sk-one", vec!["acme-1", "acme-2"]);
        let providers = save(dir.path(), &*store, &no_env, &one).await.unwrap();
        assert_eq!(providers.len(), 1);
        let account = &providers[0];
        assert_eq!(account.canonical_provider_id.as_deref(), Some("acme"));
        assert_eq!(account.account_label.as_deref(), Some("Account 1"));
        assert_eq!(account.base_url, "", "empty base URL inherits the catalog one");
        assert!(account.has_api_key);
        assert_eq!(account.models.len(), 2);
        assert_eq!(account.models[0].name, "acme-1 name");
        assert_eq!(account.models[0].context, Some(200_000));

        // A second account of the same service: distinct entry, key and model list.
        let two = account_request("acme-account-2", "Account 2", "sk-two", vec!["acme-2", "acme-3"]);
        let providers = save(dir.path(), &*store, &no_env, &two).await.unwrap();
        assert_eq!(providers.len(), 2);
        let text = read(dir.path());
        assert!(text.contains("\"canonical\": \"acme\""), "{text}");
        assert!(text.contains("\"rallyAccountLabel\": \"Account 1\""), "{text}");
        assert!(text.contains("\"rallyAccountLabel\": \"Account 2\""), "{text}");
        assert!(!text.contains("\"package\""), "package is inherited, not pinned: {text}");
        assert!(!text.contains("baseURL"), "base URL is inherited, not pinned: {text}");
        assert!(!text.contains("sk-one") && !text.contains("sk-two"), "keys never reach config: {text}");
        let root: Value = serde_json::from_str(&text).unwrap();
        let parsed = rally_ai::catalog::config::parse_providers(root.get("providers").unwrap());
        assert_eq!(parsed.len(), 2);
        assert!(parsed.iter().all(|(_, p)| p.canonical.as_deref() == Some("acme") && p.package.is_none()));
        let (row_one, key_one) = active_key(&*store, "acme-account-1").await.unwrap().unwrap();
        let (row_two, key_two) = active_key(&*store, "acme-account-2").await.unwrap().unwrap();
        assert_eq!((key_one.as_str(), row_one.label.as_str()), ("sk-one", "Account 1"));
        assert_eq!((key_two.as_str(), row_two.label.as_str()), ("sk-two", "Account 2"));

        // replaceModels: the batch becomes the whole list; the key is kept, the other
        // account is untouched.
        let mut replace = account_request("acme-account-1", "Account 1", "unused", vec!["acme-9"]);
        replace.api_key = None;
        let providers = save(dir.path(), &*store, &no_env, &replace).await.unwrap();
        let account_one = providers.iter().find(|p| p.provider_id == "acme-account-1").unwrap();
        let ids: Vec<&str> = account_one.models.iter().map(|m| m.model_id.as_str()).collect();
        assert_eq!(ids, ["acme-9"]);
        assert!(account_one.has_api_key);
        let account_two = providers.iter().find(|p| p.provider_id == "acme-account-2").unwrap();
        assert_eq!(account_two.models.len(), 2);

        // Without replaceModels the batch upserts alongside the existing models.
        let mut add = account_request("acme-account-1", "Account 1", "unused", vec!["acme-10"]);
        add.api_key = None;
        add.replace_models = false;
        let providers = save(dir.path(), &*store, &no_env, &add).await.unwrap();
        let account_one = providers.iter().find(|p| p.provider_id == "acme-account-1").unwrap();
        assert_eq!(account_one.models.len(), 2);

        // A legacy single-model edit of a canonical account (no canonical/package fields,
        // empty base URL as listed) keeps inheriting instead of pinning overrides.
        let mut legacy = save_request();
        legacy.provider_id = "acme-account-1".into();
        legacy.provider_name = "Acme (Account 1)".into();
        legacy.base_url = String::new();
        legacy.model_id = "acme-9".into();
        legacy.name = "Acme Nine".into();
        let providers = save(dir.path(), &*store, &no_env, &legacy).await.unwrap();
        let account_one = providers.iter().find(|p| p.provider_id == "acme-account-1").unwrap();
        assert_eq!(account_one.canonical_provider_id.as_deref(), Some("acme"));
        assert_eq!(account_one.account_label.as_deref(), Some("Account 1"));
        assert!(account_one.models.iter().any(|m| m.model_id == "acme-9" && m.name == "Acme Nine"));
        let text = read(dir.path());
        assert!(!text.contains("\"package\"") && !text.contains("baseURL"), "{text}");

        // Explicit package/base URL overrides land, then clear back to inherited.
        let mut override_save = account_request("acme-account-1", "Account 1", "unused", vec!["acme-9"]);
        override_save.api_key = None;
        override_save.base_url = "https://proxy.example/v1".into();
        override_save.package = Some(PACKAGE.into());
        let providers = save(dir.path(), &*store, &no_env, &override_save).await.unwrap();
        let account_one = providers.iter().find(|p| p.provider_id == "acme-account-1").unwrap();
        assert_eq!(account_one.base_url, "https://proxy.example/v1");
        assert!(read(dir.path()).contains("\"package\""));
        let mut inherit = account_request("acme-account-1", "Account 1", "unused", vec!["acme-9"]);
        inherit.api_key = None;
        inherit.package = Some(String::new());
        let providers = save(dir.path(), &*store, &no_env, &inherit).await.unwrap();
        let account_one = providers.iter().find(|p| p.provider_id == "acme-account-1").unwrap();
        assert_eq!(account_one.base_url, "");
        let text = read(dir.path());
        assert!(!text.contains("\"package\"") && !text.contains("baseURL"), "{text}");

        // Renaming an account without a new key renames its credential row too.
        let mut rename = account_request("acme-account-2", "Account Two", "unused", vec!["acme-2", "acme-3"]);
        rename.api_key = None;
        let providers = save(dir.path(), &*store, &no_env, &rename).await.unwrap();
        let account_two = providers.iter().find(|p| p.provider_id == "acme-account-2").unwrap();
        assert_eq!(account_two.account_label.as_deref(), Some("Account Two"));
        let (row_two, key_two) = active_key(&*store, "acme-account-2").await.unwrap().unwrap();
        assert_eq!((key_two.as_str(), row_two.label.as_str()), ("sk-two", "Account Two"));

        // An empty batch is a provider-only save (account first, models later).
        let empty = account_request("acme-account-3", "Account 3", "sk-three", vec![]);
        let providers = save(dir.path(), &*store, &no_env, &empty).await.unwrap();
        let account_three = providers.iter().find(|p| p.provider_id == "acme-account-3").unwrap();
        assert!(account_three.models.is_empty() && account_three.has_api_key);
    }

    #[tokio::test]
    async fn batch_validation_refuses_duplicates_and_bad_account_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        let cases: Vec<Box<dyn Fn(&mut CustomModelSaveRequest)>> = vec![
            // Duplicate model ids in one batch.
            Box::new(|r| r.models = Some(vec![batch_model("acme-1"), batch_model("acme-1")])),
            // Empty base URL without a canonical provider to inherit from.
            Box::new(|r| r.canonical_provider_id = None),
            Box::new(|r| r.canonical_provider_id = Some("bad id".into())),
            Box::new(|r| r.account_label = Some("x".repeat(101))),
            Box::new(|r| r.package = Some("not a package!".into())),
            Box::new(|r| r.models = Some(vec![batch_model("has space")])),
            Box::new(|r| {
                let mut model = batch_model("acme-1");
                model.context = Some(100);
                model.output = Some(200);
                r.models = Some(vec![model]);
            }),
        ];
        for mutate in cases {
            let mut request = account_request("acme-account-1", "Account 1", "sk-one", vec!["acme-1"]);
            mutate(&mut request);
            let error = save(dir.path(), &*store, &no_env, &request).await.unwrap_err();
            assert_eq!(error.status(), StatusCode::BAD_REQUEST, "{error}");
        }
        assert!(!dir.path().join(FILE).exists(), "a refused save writes nothing");
        assert!(active_key(&*store, "acme-account-1").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn delete_provider_removes_entry_and_keys_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryCredentialStore::shared();
        save(
            dir.path(),
            &*store,
            &no_env,
            &account_request("acme-account-1", "Account 1", "sk-one", vec!["acme-1"]),
        )
        .await
        .unwrap();
        save(
            dir.path(),
            &*store,
            &no_env,
            &account_request("acme-account-2", "Account 2", "sk-two", vec!["acme-2"]),
        )
        .await
        .unwrap();

        let request = CustomProviderDeleteRequest { provider_id: "acme-account-1".into() };
        let providers = delete_provider(dir.path(), &*store, &no_env, &request).await.unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].provider_id, "acme-account-2");
        assert!(!read(dir.path()).contains("acme-account-1"));
        assert!(active_key(&*store, "acme-account-1").await.unwrap().is_none());
        let (_, key_two) = active_key(&*store, "acme-account-2").await.unwrap().unwrap();
        assert_eq!(key_two, "sk-two", "the other account's key survives");

        let error = delete_provider(dir.path(), &*store, &no_env, &request).await.unwrap_err();
        assert_eq!(error.status(), StatusCode::NOT_FOUND);
        let bad = CustomProviderDeleteRequest { provider_id: "bad id".into() };
        let error = delete_provider(dir.path(), &*store, &no_env, &bad).await.unwrap_err();
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn catalog_projection_carries_defaults_and_capabilities() {
        use rally_ai::catalog::{Capabilities, Limit, ModelInfo, ProviderInfo, Snapshot};
        let settings = |url: &str| {
            let mut map = Map::new();
            map.insert("baseURL".into(), Value::String(url.into()));
            Some(map)
        };
        // Provider without its own base URL: the first model that declares one supplies it.
        let mut info = ProviderInfo::empty("acme");
        info.name = "Acme".into();
        info.package = "@opencode/ai/providers/acme".into();
        let mut chat = ModelInfo::default_for("acme", "acme-1");
        chat.name = "Acme One".into();
        chat.limit = Limit { context: 200_000, input: None, output: 32_000 };
        chat.capabilities = Capabilities {
            tools: false,
            freeform: None,
            input: vec!["text".into()],
            output: vec!["text".into(), "image".into()],
            temperature: None,
        };
        chat.enabled = false;
        let mut vision = ModelInfo::default_for("acme", "acme-vision");
        vision.settings = settings("https://api.acme.example/v1");
        vision.kind = Some("image".into());
        let acme = Snapshot {
            info,
            models: vec![chat, vision],
            environment: vec!["ACME_API_KEY".into()],
        };
        // Provider-level base URL wins over a model's; an empty package is absent.
        let mut info = ProviderInfo::empty("globex");
        info.name = "Globex".into();
        info.settings = settings("https://api.globex.example/v1");
        let mut model = ModelInfo::default_for("globex", "globex-1");
        model.settings = settings("https://other.example/v1");
        let globex = Snapshot { info, models: vec![model], environment: vec![] };

        let providers = project_catalog(&[acme, globex]);
        assert_eq!(providers.len(), 2);
        let acme = &providers[0];
        assert_eq!(acme.provider_id, "acme");
        assert_eq!(acme.name, "Acme");
        assert_eq!(acme.base_url.as_deref(), Some("https://api.acme.example/v1"));
        assert_eq!(acme.package.as_deref(), Some("@opencode/ai/providers/acme"));
        assert_eq!(acme.env, ["ACME_API_KEY"]);
        let chat = &acme.models[0];
        assert_eq!(chat.model_id, "acme-1");
        assert_eq!(chat.name, "Acme One");
        assert_eq!(chat.context, Some(200_000));
        assert_eq!(chat.output, Some(32_000));
        assert!(!chat.tools && !chat.image_input && chat.image_output && chat.disabled);
        assert!(acme.models[1].image_output, "image kind counts as image output");
        assert!(!acme.models[1].disabled);
        let globex = &providers[1];
        assert_eq!(globex.base_url.as_deref(), Some("https://api.globex.example/v1"));
        assert_eq!(globex.package, None);
        assert!(globex.env.is_empty());
    }

    #[test]
    fn discovered_models_parse_names_and_skip_junk() {
        let models = discovered_models(
            br#"{"data":[{"id":"acme-1","name":"Acme One"},{"id":"acme-2","display_name":"Acme Two"},"acme-3",{"name":"no id"},{"id":""},42]}"#,
        )
        .unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].model_id, "acme-1");
        assert_eq!(models[0].name.as_deref(), Some("Acme One"));
        assert_eq!(models[1].name.as_deref(), Some("Acme Two"));
        assert_eq!(models[2].model_id, "acme-3");
        assert_eq!(models[2].name, None);
        // A bare array works too; other shapes are not a model list.
        assert_eq!(discovered_models(br#"[{"id":"x"}]"#).unwrap().len(), 1);
        assert!(discovered_models(br#"{"error":"nope"}"#).is_none());
        assert!(discovered_models(b"42").is_none());
        assert!(discovered_models(b"not json").is_none());
    }

}
