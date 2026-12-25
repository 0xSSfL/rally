//! `/api/rally/extensions`: skills/plugins configuration in the owner's own `rally.json`,
//! managed from the GUI.
//!
//! Config only, by design: install/remove edit the `skills`/`plugins` entries and
//! disable/enable add/remove a `skill.use`/`plugin.use` deny statement in `policies[]`.
//! Disable/enable are wildcard-aware against the top-level `policies[]` (last matching
//! statement wins, as at evaluation): disable appends a deny unless the effective decision
//! for the resource is already deny (an exact or wildcard deny), and enable removes the
//! exact deny and appends a winning exact allow when a wildcard deny would still block.
//! Nothing is downloaded, installed or executed here — a plugin named in `plugins[]` is
//! fetched and loaded by the normal config load, so every change takes effect on restart /
//! next load and the answer says `restartRequired: true`. Remove deletes the config entry
//! only; it never writes the upstream `-value` disabled marker (that is what the deny
//! policy is for).
//!
//! The file is rally's own writable config (`<config>/rally.json`, i.e.
//! `~/.config/rally/rally.json`) — never a project file and never another tool's config
//! (see `AGENTS.md`). Writes edit one array at a time through the JSONC editor, so
//! comments and unrelated keys survive (comments *inside* the edited array do not), and
//! land atomically (temp file + rename) with `0600` permissions, like
//! [`crate::rally_custom_models`]. A deduplicated no-op writes nothing at all and answers
//! `changed: false` (a real write answers `changed: true`). Before a
//! write lands, the edited document is read back through the real config normalizer
//! (`rally_config::normalize`): it must project to the intended skills/plugins, keep the
//! intended policies, and introduce no new normalization diagnostics for these keys.
//!
//! Projection is schema-valid entries only, mirroring the config loader: skill sources
//! are strings (`skills[]`, or `{paths, urls}` flattened); plugin entries are strings or
//! `{package, options?}` objects (legacy `plugin[]` folded in first, its valid
//! `[name, options]` tuples converted) with options redacted to `hasOptions` presence —
//! options can hold secrets and are never returned; policies are only `skill.use` /
//! `plugin.use` statements with an `allow`/`deny` effect. Schema-invalid entries
//! (`{target}` plugin objects, malformed legacy tuples, other policy actions, …) are
//! dropped from the answer but preserved verbatim in the file by writes, as are plugin
//! options and unrelated policies. A key in a wholly wrong shape (`skills` not an
//! array/object, `plugins`/`policies` not an array) projects empty and refuses writes
//! that would have to replace it. Legacy policy spellings (`experimental.policies`,
//! `integration.use` with a `skill:`/`plugin:` resource prefix) are not projected or
//! edited; only top-level `policies[]` is.
//!
//! `rally.jsonc` beside `rally.json` outranks it at load time and is never read or
//! written here; the state carries `configFile` plus `shadowedByJsonc` so the GUI can
//! warn instead of implying these entries are the ones in effect.
//!
//! Security: `value` is validated before the file is even read — non-empty,
//! length-capped, no control characters (newlines included). It only ever lands as a
//! JSON string in the config, never in a shell or installer, so spaces, backslashes and
//! URL `?`/`#` are allowed and existing path/URL entries stay manageable. For
//! disable/enable the value becomes a policy resource, so wildcard `*`/`?` are refused.

use std::path::{Path, PathBuf};

use axum::http::StatusCode;
use rally_server::rally_api::{
    ExtensionPolicy, ExtensionsState, ExtensionsUpdateOutcome, ExtensionsUpdateRequest,
};
use rally_server::ApiError;
use serde_json::{Map, Value};

/// Rally's own writable config file name (`rally_config::discovery::WRITE_NAME`).
const FILE: &str = "rally.json";
/// The higher-precedence sibling this endpoint surfaces but never touches.
const SHADOW_FILE: &str = "rally.jsonc";
/// Cap on `value`: an npm name is at most 214 characters; a path or URL gets more room,
/// but not unbounded room in the owner's config.
const MAX_VALUE_CHARS: usize = 1024;
/// Serializes read-modify-write so two updates cannot land over each other. Reads stay
/// lock-free (the file lands by atomic rename). Like the sandbox/custom-models writes,
/// this does not exclude those endpoints' writes to the same file.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn typed(status: StatusCode, tag: &str, message: impl Into<String>) -> ApiError {
    ApiError::Typed { status, body: serde_json::json!({ "_tag": tag, "message": message.into() }) }
}
fn invalid(message: impl Into<String>) -> ApiError {
    typed(StatusCode::BAD_REQUEST, "ExtensionsInvalid", message)
}
fn failed(message: impl Into<String>) -> ApiError {
    typed(StatusCode::INTERNAL_SERVER_ERROR, "ExtensionsFailed", message)
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Skill,
    Plugin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Install,
    Remove,
    Disable,
    Enable,
}

/// One validated `value`: trimmed, non-empty, length-capped, no control characters.
/// Everything else printable is allowed — the value is stored only as a JSON string, so
/// a path with spaces or backslashes and a URL with `?query`/`#fragment` are legitimate
/// existing entries the GUI must be able to install and remove. For disable/enable the
/// value becomes a policy resource matched by wildcard, so `*` and `?` are refused
/// there (a deny must name one skill/plugin, never a pattern).
///
/// A leading `-` is the upstream disabled-entry marker, not a name: refused for
/// install/disable/enable, allowed for remove so a `-name` entry the GUI listed can
/// still be deleted.
fn validate_value(action: Action, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let reject = |why: &str| invalid(format!("value: enter a skill source/id or a plugin npm name/path ({why})"));
    if value.is_empty() {
        return Err(reject("it is empty"));
    }
    if value.chars().count() > MAX_VALUE_CHARS {
        return Err(reject(&format!("at most {MAX_VALUE_CHARS} characters")));
    }
    if value.chars().any(char::is_control) {
        return Err(reject("no control characters or newlines"));
    }
    if matches!(action, Action::Disable | Action::Enable) && value.chars().any(|c| c == '*' || c == '?') {
        return Err(reject("no wildcard \"*\" or \"?\" in a policy resource"));
    }
    if value.starts_with('-') && (action != Action::Remove || value == "-" || value.starts_with("--")) {
        return Err(reject("a leading \"-\" is the disabled-entry marker, not a name"));
    }
    Ok(value.to_string())
}

fn validate_request(request: &ExtensionsUpdateRequest) -> Result<(Kind, Action, String), ApiError> {
    let kind = match request.kind.trim() {
        "skill" => Kind::Skill,
        "plugin" => Kind::Plugin,
        _ => return Err(invalid("kind: use \"skill\" or \"plugin\"")),
    };
    let action = match request.action.trim() {
        "install" => Action::Install,
        "remove" => Action::Remove,
        "disable" => Action::Disable,
        "enable" => Action::Enable,
        _ => return Err(invalid("action: use \"install\", \"remove\", \"disable\" or \"enable\"")),
    };
    let value = validate_value(action, &request.value)?;
    Ok((kind, action, value))
}

// ---------------------------------------------------------------------------
// Config file: read, project, write
// ---------------------------------------------------------------------------

/// The config directory the owner's `rally.json` lives in.
pub fn config_dir() -> PathBuf {
    rally_util::Global::resolve().config
}

/// The owner's config document: raw text (for comment-preserving edits) plus its parsed
/// root. A missing/empty file is an empty document, not an error.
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
            "{} is not valid JSON/JSONC with an object at the top; fix it by hand — skills/plugins were not changed",
            path.display()
        ))),
    }
}

/// A key in a wholly wrong shape, where a write would have to replace the owner's value
/// to proceed. Refusing beats clobbering; reads project such a key as empty instead.
fn malformed(key: &str, path: &Path, shape: &str) -> ApiError {
    failed(format!(
        "\"{key}\" in {} is not {shape}; fix it by hand — skills/plugins were not changed",
        path.display()
    ))
}

fn string_entries(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

/// Projected skill sources: `skills[]` strings, or the `{paths, urls}` object form
/// flattened paths-first (the config loader's order). Non-strings and wrong shapes drop.
fn projected_skills(root: &Value) -> Vec<String> {
    match root.get("skills") {
        Some(Value::Array(_)) => string_entries(root.get("skills")),
        Some(Value::Object(object)) => {
            let mut sources = string_entries(object.get("paths"));
            sources.extend(string_entries(object.get("urls")));
            sources
        }
        _ => Vec::new(),
    }
}

/// A schema-valid native plugin entry's name: itself when a string, else the `package`
/// of a `{package, options?}` object whose options, when present, are an object.
/// `{target}` objects, non-object options and everything else are schema-invalid.
fn plugin_name(entry: &Value) -> Option<&str> {
    match entry {
        Value::String(name) => Some(name.as_str()),
        Value::Object(object) => {
            let package = object.get("package")?.as_str()?;
            match object.get("options") {
                None | Some(Value::Object(_)) => Some(package),
                Some(_) => None,
            }
        }
        _ => None,
    }
}

/// A legacy `plugin[]` entry converted to native form when schema-valid: a string, or
/// exactly `[name, options-object]` (`legacy::decode_plugin_spec`). Anything else is
/// invalid and returns `None`.
fn legacy_plugin(entry: &Value) -> Option<Value> {
    match entry {
        Value::String(_) => Some(entry.clone()),
        Value::Array(tuple) if tuple.len() == 2 && tuple[0].is_string() && tuple[1].is_object() => {
            let mut object = Map::new();
            object.insert("package".into(), tuple[0].clone());
            object.insert("options".into(), tuple[1].clone());
            Some(Value::Object(object))
        }
        _ => None,
    }
}

/// One projected plugin entry: strings verbatim; objects as `{package}` plus
/// `hasOptions: true` when options are present. Options themselves — which can hold
/// secrets — are never returned.
fn projected_plugin(entry: &Value) -> Option<Value> {
    let name = plugin_name(entry)?;
    match entry {
        Value::String(_) => Some(entry.clone()),
        Value::Object(object) => {
            let mut projected = Map::new();
            projected.insert("package".into(), Value::String(name.to_string()));
            if object.contains_key("options") {
                projected.insert("hasOptions".into(), Value::Bool(true));
            }
            Some(Value::Object(projected))
        }
        _ => None,
    }
}

/// Projected plugin entries in load order: valid legacy `plugin[]` entries first, then
/// valid native `plugins[]` entries. Invalid entries drop from the projection.
fn projected_plugins(root: &Value) -> Vec<Value> {
    let mut entries = Vec::new();
    if let Some(Value::Array(items)) = root.get("plugin") {
        entries.extend(items.iter().filter_map(legacy_plugin).filter_map(|entry| projected_plugin(&entry)));
    }
    if let Some(Value::Array(items)) = root.get("plugins") {
        entries.extend(items.iter().filter_map(projected_plugin));
    }
    entries
}

/// One projected policy, when schema-valid for this endpoint: `skill.use`/`plugin.use`
/// with a string resource and an `allow`/`deny` effect.
fn projected_policy(entry: &Value) -> Option<ExtensionPolicy> {
    let object = entry.as_object()?;
    let action = object.get("action")?.as_str()?;
    if action != "skill.use" && action != "plugin.use" {
        return None;
    }
    let resource = object.get("resource")?.as_str()?;
    let effect = object.get("effect")?.as_str()?;
    if effect != "allow" && effect != "deny" {
        return None;
    }
    Some(ExtensionPolicy { action: action.to_string(), resource: resource.to_string(), effect: effect.to_string() })
}

fn projected_policies(root: &Value) -> Vec<ExtensionPolicy> {
    match root.get("policies") {
        Some(Value::Array(items)) => items.iter().filter_map(projected_policy).collect(),
        _ => Vec::new(),
    }
}

/// The wire state of a parsed config root in `dir`.
fn project(root: &Value, dir: &Path) -> ExtensionsState {
    ExtensionsState {
        skills: projected_skills(root),
        plugins: projected_plugins(root),
        policies: projected_policies(root),
        config_file: dir.join(FILE).display().to_string(),
        shadowed_by_jsonc: dir.join(SHADOW_FILE).is_file(),
    }
}

/// Atomically replace `<dir>/rally.json` with `text`, owner-only (`0600` from creation,
/// so the file is never briefly readable): temp file in the same directory + rename.
fn write_config(dir: &Path, text: &str) -> Result<(), ApiError> {
    std::fs::create_dir_all(dir).map_err(|e| failed(format!("Could not create {}: {e}", dir.display())))?;
    let path = dir.join(FILE);
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{FILE}.tmp-{}-{stamp}-{seq}", std::process::id()));
    let write = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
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

/// One JSONC edit at a key path (`value: None` deletes the property), preserving
/// everything else in the document.
fn edit_path(text: &str, path: &[&str], value: Option<&Value>, file: &Path) -> Result<String, ApiError> {
    let segments: Vec<rally_config::jsonc_edit::Segment> =
        path.iter().map(|segment| rally_config::jsonc_edit::Segment::Key((*segment).to_string())).collect();
    rally_config::jsonc_edit::apply_modify(text, &segments, value, &rally_config::jsonc_edit::ModifyOptions::formatted())
        .map_err(|e| failed(format!("Could not edit {}: {e}", file.display())))
}

// ---------------------------------------------------------------------------
// Transforms: (root, kind, action, value) → edits; empty = no-op.
// Raw entries are preserved verbatim; only schema-valid matches are touched.
// ---------------------------------------------------------------------------

type Edits = Vec<(Vec<&'static str>, Option<Value>)>;

fn edit(key: &'static str, value: Option<Value>) -> (Vec<&'static str>, Option<Value>) {
    (vec![key], value)
}

/// Raw array entries of `key`: absent is empty, present-but-not-an-array refuses a write.
fn raw_array<'a>(root: &'a Value, key: &str, path: &Path) -> Result<Option<&'a Vec<Value>>, ApiError> {
    match root.get(key) {
        None => Ok(None),
        Some(Value::Array(items)) => Ok(Some(items)),
        Some(_) => Err(malformed(key, path, "an array")),
    }
}

fn skill_transform(root: &Value, path: &Path, action: Action, value: &str) -> Result<Edits, ApiError> {
    match root.get("skills") {
        None => Ok(match action {
            Action::Install => vec![edit("skills", Some(Value::Array(vec![Value::String(value.to_string())])))],
            _ => Vec::new(),
        }),
        Some(Value::Array(items)) => {
            let mut kept: Vec<Value> = items.clone();
            match action {
                Action::Install => {
                    if kept.iter().any(|entry| entry.as_str() == Some(value)) {
                        return Ok(Vec::new());
                    }
                    kept.push(Value::String(value.to_string()));
                }
                Action::Remove => {
                    kept.retain(|entry| entry.as_str() != Some(value));
                    if kept.len() == items.len() {
                        return Ok(Vec::new());
                    }
                }
                _ => unreachable!("skill_transform handles install/remove"),
            }
            Ok(vec![edit("skills", Some(Value::Array(kept)))])
        }
        Some(Value::Object(object)) => {
            // Edit `paths`/`urls` in place: extra keys and invalid entries survive.
            let mut edits = Vec::new();
            let mut present = false;
            for key in ["paths", "urls"] {
                match object.get(key) {
                    None => {}
                    Some(Value::Array(items)) => {
                        if items.iter().any(|entry| entry.as_str() == Some(value)) {
                            present = true;
                        }
                        if action == Action::Remove {
                            let kept: Vec<Value> =
                                items.iter().filter(|entry| entry.as_str() != Some(value)).cloned().collect();
                            if kept.len() != items.len() {
                                edits.push((vec!["skills", key], Some(Value::Array(kept))));
                            }
                        }
                    }
                    Some(_) => return Err(malformed(&format!("skills.{key}"), path, "an array of sources")),
                }
            }
            if action == Action::Install {
                if present {
                    return Ok(Vec::new());
                }
                let key = if value.starts_with("http://") || value.starts_with("https://") { "urls" } else { "paths" };
                let mut items = match object.get(key) {
                    Some(Value::Array(items)) => items.clone(),
                    _ => Vec::new(),
                };
                items.push(Value::String(value.to_string()));
                edits.push((vec!["skills", key], Some(Value::Array(items))));
            }
            Ok(edits)
        }
        Some(_) => Err(malformed("skills", path, "an array of sources or a {paths, urls} object")),
    }
}

/// A plugin name without the upstream `-` disabled-entry marker.
fn bare(name: &str) -> &str {
    name.strip_prefix('-').unwrap_or(name)
}

fn plugin_transform(root: &Value, path: &Path, action: Action, value: &str) -> Result<Edits, ApiError> {
    let legacy = raw_array(root, "plugin", path)?;
    let native = raw_array(root, "plugins", path)?;
    // Working list in load order: valid legacy entries converted to native form, then
    // native entries verbatim (invalid ones included — preserved, never matched).
    // Invalid legacy entries stay behind under `plugin[]`.
    let mut working: Vec<Value> = Vec::new();
    let mut legacy_leftovers: Vec<Value> = Vec::new();
    if let Some(items) = legacy {
        for entry in items {
            match legacy_plugin(entry) {
                Some(converted) => working.push(converted),
                None => legacy_leftovers.push(entry.clone()),
            }
        }
    }
    if let Some(items) = native {
        working.extend(items.iter().cloned());
    }
    let changed = match action {
        Action::Install => {
            // Already configured as a schema-valid entry: deduplicated.
            if working.iter().any(|entry| plugin_name(entry) == Some(value)) {
                return Ok(Vec::new());
            }
            // A `-value` entry is this plugin in its disabled-marker form; installing
            // re-enables it in place rather than listing it twice.
            let disabled = format!("-{value}");
            match working.iter().position(|entry| entry.as_str() == Some(disabled.as_str())) {
                Some(index) => working[index] = Value::String(value.to_string()),
                None => working.push(Value::String(value.to_string())),
            }
            true
        }
        Action::Remove => {
            // Delete schema-valid entries however spelled: string, `-string`, or an
            // object's package. Just delete — no marker is written in its place.
            let before = working.len();
            working.retain(|entry| plugin_name(entry).is_none_or(|name| bare(name) != bare(value)));
            working.len() != before
        }
        _ => unreachable!("plugin_transform handles install/remove"),
    };
    if !changed {
        return Ok(Vec::new());
    }
    let mut edits = vec![edit("plugins", Some(Value::Array(working)))];
    if legacy.is_some() {
        // Valid legacy entries folded into `plugins[]` above; invalid ones stay put.
        let leftover = (!legacy_leftovers.is_empty()).then(|| Value::Array(legacy_leftovers));
        edits.push(edit("plugin", leftover));
    }
    Ok(edits)
}

/// The effective decision for `resource` under the top-level `policies[]`, mirroring
/// evaluation (`rally_config::policy::decision`): the last schema-valid statement for
/// `policy_action` whose resource pattern wildcard-matches (`*`/`?`) wins, default allow.
/// Legacy spellings (`experimental.policies`, `integration.use`) are out of scope here, as
/// everywhere in this endpoint.
fn effective_is_deny(policies: &[Value], policy_action: &str, resource: &str) -> bool {
    policies
        .iter()
        .filter_map(projected_policy)
        .filter(|policy| {
            policy.action == policy_action
                && rally_config::policy::wildcard_match(resource, &policy.resource)
        })
        .last()
        .is_some_and(|policy| policy.effect == "deny")
}

fn policy_transform(
    root: &Value,
    path: &Path,
    kind: Kind,
    action: Action,
    value: &str,
) -> Result<Edits, ApiError> {
    let policy_action = match kind {
        Kind::Skill => "skill.use",
        Kind::Plugin => "plugin.use",
    };
    // `plugin.use` matches the target without its `@version`
    // (`rally_config::policy::plugin_policy_target`), so the deny must name that
    // resource or it would never match at load time.
    let resource = match kind {
        Kind::Skill => value.to_string(),
        Kind::Plugin => rally_config::policy::plugin_policy_target(value),
    };
    let mut policies: Vec<Value> = raw_array(root, "policies", path)?.cloned().unwrap_or_default();
    let before = policies.len();
    if action == Action::Disable {
        // Wildcard-aware dedupe: an existing deny — exact or a pattern like `*`/`rev*` —
        // only deduplicates when it is the effective decision (no later matching allow
        // overrides it); otherwise append a fresh exact deny, which wins as last match.
        if effective_is_deny(&policies, policy_action, &resource) {
            return Ok(Vec::new());
        }
        policies.push(serde_json::json!({
            "action": policy_action,
            "resource": resource,
            "effect": "deny",
        }));
    } else {
        // Remove every schema-valid exact deny for this resource (including a
        // hand-written one naming the versioned value); allows, wildcard statements and
        // all other entries stay verbatim.
        policies.retain(|entry| {
            projected_policy(entry).is_none_or(|policy| {
                !(policy.action == policy_action
                    && policy.effect == "deny"
                    && (policy.resource == resource || policy.resource == value))
            })
        });
        let removed = policies.len() != before;
        if effective_is_deny(&policies, policy_action, &resource) {
            // Exact removal was not enough: a wildcard deny in the top-level policies
            // still blocks this resource. Append a winning exact allow (last match)
            // rather than deleting the owner's wildcard statement, which may cover
            // other skills/plugins too.
            policies.push(serde_json::json!({
                "action": policy_action,
                "resource": resource,
                "effect": "allow",
            }));
        } else if !removed {
            return Ok(Vec::new());
        }
    }
    Ok(vec![edit("policies", Some(Value::Array(policies)))])
}

fn transform(root: &Value, path: &Path, kind: Kind, action: Action, value: &str) -> Result<Edits, ApiError> {
    match (kind, action) {
        (Kind::Skill, Action::Install | Action::Remove) => skill_transform(root, path, action, value),
        (Kind::Plugin, Action::Install | Action::Remove) => plugin_transform(root, path, action, value),
        (_, Action::Disable | Action::Enable) => policy_transform(root, path, kind, action, value),
    }
}

// ---------------------------------------------------------------------------
// Get / update
// ---------------------------------------------------------------------------

/// `GET /api/rally/extensions`.
pub fn get(dir: &Path) -> Result<ExtensionsState, ApiError> {
    let doc = read_config(dir)?;
    Ok(project(&doc.root, dir))
}

fn outcome(state: ExtensionsState, changed: bool) -> ExtensionsUpdateOutcome {
    ExtensionsUpdateOutcome { ok: true, changed, restart_required: true, state }
}

/// Diagnostics the normalizer reports for the extension keys, as a multiset of
/// (path, message) — the baseline a write must not worsen. Array indices are dropped
/// from paths: folding/removing entries renumbers the survivors, and a pre-existing
/// invalid entry shifting index is not a new diagnostic.
fn extension_diagnostics(root: &Value) -> Vec<(Vec<String>, &'static str)> {
    rally_config::normalize(root)
        .diagnostics()
        .iter()
        .filter(|diagnostic| {
            matches!(diagnostic.path.first().map(String::as_str), Some("skills" | "plugin" | "plugins" | "policies"))
        })
        .map(|diagnostic| {
            let path = diagnostic
                .path
                .iter()
                .filter(|segment| segment.parse::<usize>().is_err())
                .cloned()
                .collect();
            (path, diagnostic.message)
        })
        .collect()
}

/// Prove the edited document reads back through the real config normalization as the
/// intended state: same projected skills/plugins, intended policies present in order
/// (legacy/experimental spellings may add more around them), and no new diagnostics
/// for the extension keys beyond what the document already had.
fn verify_normalized(before: &Value, after: &Value, expected: &ExtensionsState, dir: &Path) -> Result<(), ApiError> {
    let file = dir.join(FILE);
    let refuse = |why: &str| {
        failed(format!(
            "Refusing to write {}: the edited document does not read back through config normalization ({why})",
            file.display()
        ))
    };
    let normalized = rally_config::normalize(after);
    let Some(encoded) = normalized.encoded() else {
        return Err(refuse("the document is rejected"));
    };
    let loaded = project(encoded, dir);
    if loaded.skills != expected.skills || loaded.plugins != expected.plugins {
        return Err(refuse("skills/plugins differ from the requested change"));
    }
    let mut rest = loaded.policies.iter();
    for policy in &expected.policies {
        if !rest.any(|loaded| loaded == policy) {
            return Err(refuse("policies differ from the requested change"));
        }
    }
    let mut baseline = extension_diagnostics(before);
    for diagnostic in extension_diagnostics(after) {
        match baseline.iter().position(|known| *known == diagnostic) {
            Some(index) => {
                baseline.remove(index);
            }
            None => return Err(refuse("it introduces a new config diagnostic")),
        }
    }
    Ok(())
}

/// `POST /api/rally/extensions`: validate, transform, prove the edited document reads
/// back as the intended state, then land it atomically. Validation and shape failures
/// persist nothing; a deduplicated no-op writes nothing either and answers
/// `changed: false` (every transform returns no edits exactly when the requested state
/// already holds, so non-empty edits are the changed signal).
pub fn update(dir: &Path, request: &ExtensionsUpdateRequest) -> Result<ExtensionsUpdateOutcome, ApiError> {
    let (kind, action, value) = validate_request(request)?;
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let file = dir.join(FILE);
    let doc = read_config(dir)?;
    let before = project(&doc.root, dir);
    let edits = transform(&doc.root, &file, kind, action, &value)?;
    if edits.is_empty() {
        return Ok(outcome(before, false));
    }
    // The state the edits should produce, computed on the parsed root.
    let mut expected_root = doc.root.as_object().cloned().unwrap_or_default();
    for (path, value) in &edits {
        apply_edit(&mut expected_root, path, value);
    }
    let expected_root = Value::Object(expected_root);
    let expected = project(&expected_root, dir);

    let mut text = if doc.exists && !doc.text.trim().is_empty() {
        doc.text.clone()
    } else {
        "{\n  \"$schema\": \"https://opencode.ai/config.json\"\n}\n".to_string()
    };
    for (path, value) in &edits {
        text = edit_path(&text, path, value.as_ref(), &file)?;
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    let (check, errors) = rally_config::jsonc_edit::parse(&text, rally_config::jsonc_edit::ParseOptions::default());
    let verified_root = match check {
        Some(value) if errors.is_empty() && value.is_object() => value,
        _ => {
            return Err(failed(format!(
                "Refusing to write {}: the edited document does not read back as valid JSONC",
                file.display()
            )));
        }
    };
    let verified = project(&verified_root, dir);
    if verified != expected {
        return Err(failed(format!(
            "Refusing to write {}: the edited document does not read back with the requested change",
            file.display()
        )));
    }
    verify_normalized(&doc.root, &verified_root, &expected, dir)?;
    write_config(dir, &text)?;
    Ok(outcome(verified, true))
}

/// Apply one edit to a parsed root object (the expected-state computation).
fn apply_edit(root: &mut Map<String, Value>, path: &[&str], value: &Option<Value>) {
    match path {
        [key] => match value {
            Some(value) => {
                root.insert((*key).to_string(), value.clone());
            }
            None => {
                root.remove(*key);
            }
        },
        [key, subkey] => {
            let object = root
                .entry((*key).to_string())
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .expect("skills object form");
            match value {
                Some(value) => {
                    object.insert((*subkey).to_string(), value.clone());
                }
                None => {
                    object.remove(*subkey);
                }
            }
        }
        _ => unreachable!("edit paths are one or two keys"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(kind: &str, action: &str, value: &str) -> ExtensionsUpdateRequest {
        ExtensionsUpdateRequest { kind: kind.into(), action: action.into(), value: value.into() }
    }

    fn write(dir: &Path, text: &str) {
        std::fs::write(dir.join(FILE), text).unwrap();
    }

    fn read(dir: &Path) -> String {
        std::fs::read_to_string(dir.join(FILE)).unwrap()
    }

    #[test]
    fn absent_file_and_keys_read_as_empty_with_config_file() {
        let dir = tempfile::tempdir().unwrap();
        let state = get(dir.path()).unwrap();
        assert!(state.skills.is_empty() && state.plugins.is_empty() && state.policies.is_empty());
        assert_eq!(state.config_file, dir.path().join(FILE).display().to_string());
        assert!(!state.shadowed_by_jsonc);
        write(dir.path(), "{\n  // owner's config\n  \"model\": \"x/y\"\n}\n");
        assert!(get(dir.path()).unwrap().skills.is_empty());
        // A rally.jsonc beside it shadows it at load time; say so.
        std::fs::write(dir.path().join(SHADOW_FILE), "{}").unwrap();
        assert!(get(dir.path()).unwrap().shadowed_by_jsonc);
    }

    #[test]
    fn get_projects_only_schema_valid_entries_and_redacts_options() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{
              "skills": { "paths": ["./skills", 1], "urls": ["https://example.com/skills"] },
              "plugin": ["legacy-a", ["legacy-b", { "token": "secret-b" }], ["legacy-c"], ["legacy-d", "opts"], 7],
              "plugins": [
                "native",
                { "package": "obj", "options": { "apiKey": "secret-obj" } },
                { "package": "plain" },
                { "target": "tgt" },
                { "package": "bad-opts", "options": "nope" },
                42
              ],
              "policies": [
                { "action": "provider.use", "resource": "openai", "effect": "deny" },
                { "action": "skill.use", "resource": "review", "effect": "deny" },
                { "action": "plugin.use", "resource": "obj", "effect": "allow" },
                { "action": "skill.use", "resource": "asky", "effect": "ask" },
                { "action": "tool.use", "resource": "shell:*", "effect": "deny" },
                { "action": "skill.use", "resource": 3, "effect": "deny" },
                "junk"
              ]
            }"#,
        );
        let state = get(dir.path()).unwrap();
        assert_eq!(state.skills, ["./skills", "https://example.com/skills"]);
        assert_eq!(
            state.plugins,
            vec![
                serde_json::json!("legacy-a"),
                serde_json::json!({ "package": "legacy-b", "hasOptions": true }),
                serde_json::json!("native"),
                serde_json::json!({ "package": "obj", "hasOptions": true }),
                serde_json::json!({ "package": "plain" }),
            ]
        );
        let wire = serde_json::to_string(&state).unwrap();
        assert!(!wire.contains("secret"), "options must never be returned: {wire}");
        assert_eq!(
            state.policies,
            vec![
                ExtensionPolicy { action: "skill.use".into(), resource: "review".into(), effect: "deny".into() },
                ExtensionPolicy { action: "plugin.use".into(), resource: "obj".into(), effect: "allow".into() },
            ]
        );
    }

    #[test]
    fn install_appends_dedupes_and_preserves_the_document() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "{\n  // owner's provider config\n  \"model\": \"x/y\",\n  \"skills\": [\"./a\"]\n}\n",
        );
        let outcome = update(dir.path(), &request("skill", "install", "./b")).unwrap();
        assert!(outcome.ok && outcome.changed && outcome.restart_required);
        assert_eq!(outcome.state.skills, ["./a", "./b"]);
        let text = read(dir.path());
        assert!(text.contains("owner's provider config"), "{text}");
        assert!(text.contains("\"model\": \"x/y\""), "{text}");

        // Deduplicated install is a no-op: the file is not even rewritten.
        let again = update(dir.path(), &request("skill", "install", "./b")).unwrap();
        assert!(!again.changed, "deduplicated install is a no-op");
        assert_eq!(again.state.skills, ["./a", "./b"]);
        assert_eq!(read(dir.path()), text);

        // Plugin install dedupes against an object entry's package, and a fresh
        // install creates the array.
        let outcome = update(dir.path(), &request("plugin", "install", "@scope/tool@1.2.3")).unwrap();
        assert_eq!(outcome.state.plugins, vec![serde_json::json!("@scope/tool@1.2.3")]);
        write(dir.path(), r#"{ "plugins": [{ "package": "obj", "options": { "y": 2 } }] }"#);
        let before = read(dir.path());
        let outcome = update(dir.path(), &request("plugin", "install", "obj")).unwrap();
        assert!(!outcome.changed, "deduplicated plugin install is a no-op");
        assert_eq!(outcome.state.plugins.len(), 1);
        assert_eq!(read(dir.path()), before, "deduplicated installs write nothing");
    }

    #[test]
    fn install_creates_the_file_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("config");
        let outcome = update(&nested, &request("plugin", "install", "opencode-x")).unwrap();
        assert_eq!(outcome.state.plugins, vec![serde_json::json!("opencode-x")]);
        assert_eq!(get(&nested).unwrap(), outcome.state);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(nested.join(FILE)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn install_reenables_a_disabled_marker_entry_in_place() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), r#"{ "plugins": ["-opencode-x", "other"] }"#);
        let outcome = update(dir.path(), &request("plugin", "install", "opencode-x")).unwrap();
        assert_eq!(
            outcome.state.plugins,
            vec![serde_json::json!("opencode-x"), serde_json::json!("other")]
        );
    }

    #[test]
    fn remove_deletes_the_entry_and_writes_no_marker() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{
              "skills": ["./a", "./b", "./a"],
              "plugin": ["legacy", ["invalid-tuple"]],
              "plugins": ["keep", { "package": "obj", "options": { "k": "v" } }, "-marked", { "target": "tgt" }]
            }"#,
        );
        let outcome = update(dir.path(), &request("skill", "remove", "./a")).unwrap();
        assert!(outcome.changed);
        assert_eq!(outcome.state.skills, ["./b"]);
        // Removing an absent skill is a no-op.
        let text = read(dir.path());
        let outcome = update(dir.path(), &request("skill", "remove", "./absent")).unwrap();
        assert!(!outcome.changed, "removing an absent skill is a no-op");
        assert_eq!(read(dir.path()), text);
        for value in ["obj", "marked", "legacy"] {
            let outcome = update(dir.path(), &request("plugin", "remove", value)).unwrap();
            assert!(
                !outcome.state.plugins.iter().any(|entry| plugin_name(entry).is_some_and(|n| bare(n) == value)),
                "{value}: {:?}",
                outcome.state.plugins
            );
        }
        let state = get(dir.path()).unwrap();
        assert_eq!(state.plugins, vec![serde_json::json!("keep")]);
        let text = read(dir.path());
        assert!(!text.contains("-obj"), "{text}");
        // Schema-invalid entries are preserved verbatim, not silently deleted:
        // the {target} object stays in plugins[], the invalid tuple stays in plugin[].
        assert!(text.contains("\"target\": \"tgt\""), "{text}");
        assert!(text.contains("invalid-tuple"), "{text}");
        // Removing what is not there (or only there invalidly) is a no-op.
        let outcome = update(dir.path(), &request("plugin", "remove", "tgt")).unwrap();
        assert!(!outcome.changed, "removing an absent plugin is a no-op");
        assert_eq!(outcome.state.plugins, vec![serde_json::json!("keep")]);
        assert_eq!(read(dir.path()), text);
    }

    #[test]
    fn writes_preserve_options_other_policies_and_invalid_entries() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{
              "plugins": [{ "package": "obj", "options": { "apiKey": "secret-obj" } }, 42],
              "policies": [
                { "action": "provider.use", "resource": "openai", "effect": "deny" },
                "junk"
              ]
            }"#,
        );
        update(dir.path(), &request("plugin", "install", "new-plugin")).unwrap();
        update(dir.path(), &request("skill", "disable", "review")).unwrap();
        let text = read(dir.path());
        assert!(text.contains("secret-obj"), "options stay in the file: {text}");
        assert!(text.contains("provider.use") && text.contains("junk") && text.contains("42"), "{text}");
        let state = get(dir.path()).unwrap();
        assert!(!serde_json::to_string(&state).unwrap().contains("secret-obj"));
    }

    #[test]
    fn disable_adds_a_deny_policy_and_enable_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let outcome = update(dir.path(), &request("skill", "disable", "review")).unwrap();
        assert!(outcome.changed);
        assert_eq!(
            outcome.state.policies,
            vec![ExtensionPolicy { action: "skill.use".into(), resource: "review".into(), effect: "deny".into() }]
        );
        // Deduplicated: a second disable writes nothing.
        let text = read(dir.path());
        let outcome = update(dir.path(), &request("skill", "disable", "review")).unwrap();
        assert!(!outcome.changed, "deduplicated disable is a no-op");
        assert_eq!(outcome.state.policies.len(), 1);
        assert_eq!(read(dir.path()), text);

        // A plugin deny names the version-stripped target, the resource `plugin.use`
        // actually matches; enable by the versioned value removes it.
        let outcome = update(dir.path(), &request("plugin", "disable", "@scope/tool@1.2.3")).unwrap();
        assert!(outcome
            .state
            .policies
            .iter()
            .any(|p| p.action == "plugin.use" && p.resource == "@scope/tool" && p.effect == "deny"));
        let outcome = update(dir.path(), &request("plugin", "enable", "@scope/tool@1.2.3")).unwrap();
        assert!(!outcome.state.policies.iter().any(|p| p.action == "plugin.use"));

        // Enable removes the deny and leaves other policies alone.
        let outcome = update(dir.path(), &request("skill", "enable", "review")).unwrap();
        assert!(outcome.state.policies.is_empty());
        // Enabling what was never disabled is a no-op.
        let text = read(dir.path());
        let outcome = update(dir.path(), &request("skill", "enable", "review")).unwrap();
        assert!(!outcome.changed, "enabling what was never disabled is a no-op");
        assert_eq!(read(dir.path()), text);
    }

    #[test]
    fn disable_after_an_allow_appends_a_winning_deny() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{ "policies": [
              { "action": "skill.use", "resource": "review", "effect": "deny" },
              { "action": "skill.use", "resource": "review", "effect": "allow" },
              { "action": "provider.use", "resource": "openai", "effect": "deny" }
            ] }"#,
        );
        // The existing deny is overridden by the later allow, so disable must append.
        let outcome = update(dir.path(), &request("skill", "disable", "review")).unwrap();
        assert_eq!(outcome.state.policies.len(), 3);
        assert_eq!(outcome.state.policies[2].effect, "deny");
        // Enable then removes both denies, keeping the allow (and the provider policy
        // stays in the file, unprojected).
        let outcome = update(dir.path(), &request("skill", "enable", "review")).unwrap();
        assert_eq!(
            outcome.state.policies,
            vec![ExtensionPolicy { action: "skill.use".into(), resource: "review".into(), effect: "allow".into() }]
        );
        assert!(read(dir.path()).contains("provider.use"));
    }

    #[test]
    fn disable_dedupe_is_wildcard_aware() {
        // A wildcard deny already blocks the skill: disable is a no-op, nothing appended.
        for pattern in ["*", "rev*", "rev?ew"] {
            let dir = tempfile::tempdir().unwrap();
            write(
                dir.path(),
                &format!(r#"{{ "policies": [{{ "action": "skill.use", "resource": "{pattern}", "effect": "deny" }}] }}"#),
            );
            let text = read(dir.path());
            let outcome = update(dir.path(), &request("skill", "disable", "review")).unwrap();
            assert!(!outcome.changed, "{pattern} deny already disables review");
            assert_eq!(outcome.state.policies.len(), 1);
            assert_eq!(read(dir.path()), text);
        }
        // A later wildcard allow overrides an earlier deny (exact or wildcard), so the
        // effective decision is allow and disable must append a winning exact deny.
        for policies in [
            r#"[
              { "action": "skill.use", "resource": "review", "effect": "deny" },
              { "action": "skill.use", "resource": "*", "effect": "allow" }
            ]"#,
            r#"[
              { "action": "skill.use", "resource": "rev*", "effect": "deny" },
              { "action": "skill.use", "resource": "*", "effect": "allow" }
            ]"#,
            // A wildcard allow alone likewise does not dedupe a disable.
            r#"[{ "action": "skill.use", "resource": "*", "effect": "allow" }]"#,
        ] {
            let dir = tempfile::tempdir().unwrap();
            write(dir.path(), &format!(r#"{{ "policies": {policies} }}"#));
            let outcome = update(dir.path(), &request("skill", "disable", "review")).unwrap();
            assert!(outcome.changed, "{policies}");
            let last = outcome.state.policies.last().unwrap();
            assert_eq!((last.resource.as_str(), last.effect.as_str()), ("review", "deny"));
        }
        // Plugin: the wildcard is matched against the version-stripped target.
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{ "policies": [{ "action": "plugin.use", "resource": "opencode-*", "effect": "deny" }] }"#,
        );
        let outcome = update(dir.path(), &request("plugin", "disable", "opencode-x@1.2.3")).unwrap();
        assert!(!outcome.changed, "opencode-* deny already disables opencode-x");
        assert_eq!(outcome.state.policies.len(), 1);
    }

    #[test]
    fn enable_appends_a_winning_allow_over_a_wildcard_deny() {
        // Wildcard deny only, no exact deny to remove: enable appends an exact allow
        // (the wildcard statement itself stays — it may cover other skills).
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{ "policies": [{ "action": "skill.use", "resource": "*", "effect": "deny" }] }"#,
        );
        let outcome = update(dir.path(), &request("skill", "enable", "review")).unwrap();
        assert!(outcome.changed);
        assert_eq!(
            outcome.state.policies,
            vec![
                ExtensionPolicy { action: "skill.use".into(), resource: "*".into(), effect: "deny".into() },
                ExtensionPolicy { action: "skill.use".into(), resource: "review".into(), effect: "allow".into() },
            ]
        );
        // Enabling again is a no-op: the exact allow already wins, no exact deny exists.
        let text = read(dir.path());
        let outcome = update(dir.path(), &request("skill", "enable", "review")).unwrap();
        assert!(!outcome.changed);
        assert_eq!(read(dir.path()), text);
        // And disabling again appends a winning deny after that allow.
        let outcome = update(dir.path(), &request("skill", "disable", "review")).unwrap();
        assert!(outcome.changed);
        let last = outcome.state.policies.last().unwrap();
        assert_eq!((last.resource.as_str(), last.effect.as_str()), ("review", "deny"));

        // Exact deny plus wildcard deny: the exact deny is removed and a winning allow
        // appended, because removal alone would leave the wildcard blocking.
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{ "policies": [
              { "action": "skill.use", "resource": "rev*", "effect": "deny" },
              { "action": "skill.use", "resource": "review", "effect": "deny" }
            ] }"#,
        );
        let outcome = update(dir.path(), &request("skill", "enable", "review")).unwrap();
        assert!(outcome.changed);
        assert_eq!(
            outcome.state.policies,
            vec![
                ExtensionPolicy { action: "skill.use".into(), resource: "rev*".into(), effect: "deny".into() },
                ExtensionPolicy { action: "skill.use".into(), resource: "review".into(), effect: "allow".into() },
            ]
        );

        // Wildcard deny already overridden by a later exact allow: enable is a no-op.
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{ "policies": [
              { "action": "skill.use", "resource": "*", "effect": "deny" },
              { "action": "skill.use", "resource": "review", "effect": "allow" }
            ] }"#,
        );
        let text = read(dir.path());
        let outcome = update(dir.path(), &request("skill", "enable", "review")).unwrap();
        assert!(!outcome.changed);
        assert_eq!(read(dir.path()), text);

        // Plugin: the winning allow names the version-stripped target, the resource
        // `plugin.use` actually matches.
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            r#"{ "policies": [{ "action": "plugin.use", "resource": "*", "effect": "deny" }] }"#,
        );
        let outcome = update(dir.path(), &request("plugin", "enable", "@scope/tool@1.2.3")).unwrap();
        assert!(outcome.changed);
        let last = outcome.state.policies.last().unwrap();
        assert_eq!(
            (last.action.as_str(), last.resource.as_str(), last.effect.as_str()),
            ("plugin.use", "@scope/tool", "allow")
        );
    }

    #[test]
    fn paths_and_urls_with_spaces_backslashes_and_query_are_manageable() {
        let dir = tempfile::tempdir().unwrap();
        for value in [
            "./my skills/review",
            r"C:\Users\me\my plugin",
            "https://example.com/skills?pack=1#top",
            "~/skills (copy)",
        ] {
            let outcome = update(dir.path(), &request("skill", "install", value)).unwrap();
            assert!(outcome.state.skills.iter().any(|s| s == value), "{value}");
            let outcome = update(dir.path(), &request("skill", "remove", value)).unwrap();
            assert!(!outcome.state.skills.iter().any(|s| s == value), "{value}");
        }
        let outcome = update(dir.path(), &request("plugin", "install", r"C:\plugins\my plugin.js")).unwrap();
        assert_eq!(outcome.state.plugins.len(), 1);
        // Object-form skills: a URL lands in urls, a path in paths, extra keys survive.
        write(dir.path(), r#"{ "skills": { "paths": ["./a"], "extra": true } }"#);
        let outcome = update(dir.path(), &request("skill", "install", "https://example.com/s?x=1")).unwrap();
        assert_eq!(outcome.state.skills, ["./a", "https://example.com/s?x=1"]);
        assert!(read(dir.path()).contains("\"extra\": true"));
    }

    #[test]
    fn invalid_requests_are_refused_and_the_file_is_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let original = "{\n  \"skills\": [\"./a\"],\n  \"plugins\": [\"keep\"]\n}\n";
        write(dir.path(), original);
        let long = "a".repeat(MAX_VALUE_CHARS + 1);
        let cases = [
            request("skill", "install", ""),
            request("skill", "install", "   "),
            request("plugin", "install", "a\nb"),
            request("plugin", "install", "a\rb"),
            request("plugin", "install", "a\tb"),
            request("plugin", "install", "a\u{0}b"),
            request("skill", "disable", "*"),
            request("skill", "disable", "rev*"),
            request("plugin", "disable", "tool?"),
            request("plugin", "enable", "*"),
            request("plugin", "install", "-marked"),
            request("plugin", "disable", "-marked"),
            request("plugin", "remove", "--force"),
            request("plugin", "install", &long),
            request("theme", "install", "x"),
            request("skill", "uninstall", "x"),
            request("", "", ""),
        ];
        for case in &cases {
            assert!(update(dir.path(), case).is_err(), "{case:?} must be refused");
            assert_eq!(read(dir.path()), original, "{case:?} must not touch the file");
        }
        // And with no file at all, a refused request creates none.
        let empty = tempfile::tempdir().unwrap();
        assert!(update(empty.path(), &request("plugin", "install", "a\nb")).is_err());
        assert!(!empty.path().join(FILE).exists());
    }

    #[test]
    fn malformed_documents_and_key_shapes_are_refused_and_left_alone() {
        // Unparseable document: read and write both refuse.
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "{not json");
        assert!(get(dir.path()).is_err());
        assert!(update(dir.path(), &request("skill", "install", "./b")).is_err());
        assert_eq!(read(dir.path()), "{not json");

        // Wrong key shape: projects empty, writes touching that key refuse,
        // writes to other keys still work.
        for (text, kind, action) in [
            (r#"{ "skills": "./a" }"#, "skill", "install"),
            (r#"{ "skills": { "paths": "./a" } }"#, "skill", "install"),
            (r#"{ "plugins": "x" }"#, "plugin", "install"),
            (r#"{ "plugin": "x" }"#, "plugin", "install"),
            (r#"{ "policies": {} }"#, "skill", "disable"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            write(dir.path(), text);
            assert!(get(dir.path()).is_ok(), "{text}");
            assert!(update(dir.path(), &request(kind, action, "x")).is_err(), "{text}");
            assert_eq!(read(dir.path()), text);
        }
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), r#"{ "skills": "./a" }"#);
        assert!(update(dir.path(), &request("plugin", "install", "x")).is_ok());
        assert!(read(dir.path()).contains("\"skills\": \"./a\""));
    }

    #[test]
    fn outcome_serializes_flat_with_restart_required_and_shadow_fields() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SHADOW_FILE), "{}").unwrap();
        let outcome = update(dir.path(), &request("skill", "install", "./a")).unwrap();
        let wire = serde_json::to_value(&outcome).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "ok": true,
                "changed": true,
                "restartRequired": true,
                "skills": ["./a"],
                "plugins": [],
                "policies": [],
                "configFile": dir.path().join(FILE).display().to_string(),
                "shadowedByJsonc": true,
            })
        );
    }
}
