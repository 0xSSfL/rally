//! Voice dictation for the desktop GUI, Tauri-local like the TUI.
//!
//! The rally server's `/api/experimental/voice/*` is an unimplemented
//! cloud-realtime stub and is deliberately not used. Instead this module
//! drives [`rally_voice`] in-process, exactly like
//! `crates/rally-tui/src/app/voice.rs`: one warm [`rally_voice::Service`]
//! (the loaded STT model survives between recordings), one
//! [`rally_voice::Session`] per recording, and its events forwarded to the
//! webview as `voice-dictation` Tauri events. The native worker is this same
//! binary re-executed with `--rally-voice-worker`, dispatched first thing in
//! `main.rs`.
//!
//! Models are managed here, never fetched implicitly: the catalog and the
//! verified installs come from [`rally_voice::models`], a download only runs
//! from the explicit `voice_model_download` command (the Settings UI confirms
//! the size first), and starting dictation with no usable model fails with a
//! structured `no_model` error so the GUI can notify "no voice model
//! installed" and offer to open Settings instead of downloading anything.
//!
//! Settings persist to the shared `voice.*` block of `<config>/cli.json`
//! (JSONC), the same file the TUI writes, with comment-preserving edits.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, State};

use rally_voice::models::{self, DownloadProgress};
use rally_voice::{Backend, Config as VoiceConfig, EventKind};

/// Tauri event carrying one [`DictationEventPayload`] per session event.
pub const DICTATION_EVENT: &str = "voice-dictation";
/// Tauri event carrying [`DownloadProgressPayload`] during a model download.
pub const DOWNLOAD_EVENT: &str = "voice-model-download";

const SCHEMA_URL: &str = "https://opencode.ai/v2/cli.json";

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// A command failure the frontend can branch on. Serialized as
/// `{ kind, message }` in the invoke rejection, so `kind == "no_model"` is
/// how the GUI knows to show the install notification + Settings action
/// instead of a generic error toast.
#[derive(Debug, Clone, Serialize)]
pub struct VoiceError {
    pub kind: String,
    pub message: String,
}

impl VoiceError {
    fn new(kind: &str, message: impl Into<String>) -> Self {
        Self { kind: kind.to_string(), message: message.into() }
    }

    /// No usable speech model is installed (or the selected one is missing).
    fn no_model(message: impl Into<String>) -> Self {
        Self::new("no_model", message)
    }

    fn busy(message: impl Into<String>) -> Self {
        Self::new("busy", message)
    }

    fn config(message: impl Into<String>) -> Self {
        Self::new("config", message)
    }

    fn unavailable(message: impl Into<String>) -> Self {
        Self::new("unavailable", message)
    }

    fn cancelled(message: impl Into<String>) -> Self {
        Self::new("cancelled", message)
    }

    fn other(message: impl Into<String>) -> Self {
        Self::new("error", message)
    }
}

type VoiceResult<T> = Result<T, VoiceError>;

// ---------------------------------------------------------------------------
// Payloads (camelCase on the wire; mirrored by src-react/lib/voice.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceModelPayload {
    pub id: String,
    pub name: String,
    pub filename: String,
    /// Exact pinned download size in bytes.
    pub bytes: u64,
    /// Upstream estimate of RAM while loaded, in MB.
    pub estimated_ram_mb: u64,
    /// Inference engine (`whisper.cpp` for every installable model today).
    pub engine: String,
    /// Language codes Rally surfaces for filtering (`en`/`fr`/`ar`).
    pub languages: Vec<String>,
    /// Licence of the model weights as published upstream.
    pub licence: String,
    /// Badge this as a recommended pick in the chooser.
    pub recommended: bool,
    /// Qualitative speed guidance, not a measurement.
    pub speed_label: String,
    /// Qualitative quality guidance, never a measured error rate.
    pub quality_label: String,
    /// Honest Darija status (transcribed as Arabic, weak, unvalidated).
    pub darija_note: String,
    /// A complete file whose size and SHA-256 match the pinned catalog entry.
    pub installed: bool,
    /// The model dictation would use (`voice.model`, native backend only).
    pub selected: bool,
}

/// One benchmark-track candidate: shown for honesty about what is being
/// evaluated, never downloadable or selectable (`installable` is always
/// false and there is no download command for a candidate id).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceCandidatePayload {
    pub id: String,
    pub name: String,
    /// `stt` or `tts`.
    pub kind: String,
    pub engine: String,
    pub languages: Vec<String>,
    pub licence: String,
    pub status_note: String,
    pub size_label: String,
    pub installable: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceModelsPayload {
    pub models: Vec<VoiceModelPayload>,
    /// Benchmark-track models (Parakeet, Nemotron, Qwen3-ASR, Darija
    /// wav2vec2 experiment, Kokoro/Piper TTS); not installable yet.
    pub candidates: Vec<VoiceCandidatePayload>,
    pub selected_model: String,
    pub language: String,
    pub auto_send: bool,
    /// `native` or `python` (the compatibility worker).
    pub backend: String,
    /// Whether the native whisper.cpp engine was compiled into this build.
    pub native_available: bool,
    /// Custom `voice.modelDir`, when set; selecting a model clears it.
    pub model_dir: Option<String>,
    /// Model id currently downloading, if any.
    pub downloading: Option<String>,
    /// A `voice.*` problem worth showing instead of silently using defaults.
    pub config_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceSettingsPayload {
    pub selected_model: String,
    pub language: String,
    pub auto_send: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationStartedPayload {
    pub session: u64,
    /// `voice.autoSend` captured at start; a settings change mid-recording
    /// must not flip what this recording does with its transcript.
    pub auto_send: bool,
}

/// One `voice-dictation` event. `kind` is `started`, `level`,
/// `transcribing`, `transcript`, `no_speech`, `cancelled` or `error`;
/// `level` is set for `level`, `text` for `transcript`, `message` for
/// `error`. Terminal kinds (`transcript`, `no_speech`, `cancelled`,
/// `error`) end the session: at most one is ever emitted per session.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationEventPayload {
    pub session: u64,
    pub kind: String,
    pub level: Option<f32>,
    pub text: Option<String>,
    pub message: Option<String>,
    pub auto_send: bool,
}

/// One `voice-model-download` event. `kind` is `downloading`, `verifying`,
/// `installed`, `cancelled` or `error`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgressPayload {
    pub model: String,
    pub kind: String,
    pub received: Option<u64>,
    pub total: Option<u64>,
    pub message: Option<String>,
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// The recording in flight. The session sits behind a mutex because the
/// event pump thread and the finish/cancel commands both need it;
/// `Session::try_recv` is non-blocking, so the lock is never held long.
#[derive(Clone)]
struct ActiveSession {
    id: u64,
    session: Arc<Mutex<rally_voice::Session>>,
    auto_send: bool,
    /// Set by cancel before the worker is asked to stop, so the pump can
    /// report `cancelled` exactly once and never deliver a queued
    /// transcript afterwards (cancel wins, like the TUI).
    cancelled: Arc<AtomicBool>,
}

#[derive(Default)]
struct Inner {
    /// The warm STT service and the config it was built from, with
    /// `autoSend` normalised out: flipping delivery must not reload the
    /// model, but a model/language/backend change gets a fresh worker.
    service: Option<(VoiceConfig, rally_voice::Service)>,
    /// At most one dictation at a time.
    active: Option<ActiveSession>,
    /// At most one model download at a time: its id and cancel flag.
    download: Option<(String, Arc<AtomicBool>)>,
}

/// Tauri-managed voice state. Cheap to clone (one shared `Inner`), so
/// commands can hand it to blocking threads and the event pump.
#[derive(Clone, Default)]
pub struct VoiceState {
    inner: Arc<Mutex<Inner>>,
}

impl VoiceState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A poisoned lock only means some earlier command panicked; the
        // state itself (options and flags) is still coherent.
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Cancel the recording in flight, if any. The pump emits the terminal
    /// `cancelled` event and clears the slot.
    fn cancel_active(&self) {
        let active = self.lock().active.clone();
        if let Some(active) = active {
            cancel_session(&active);
        }
    }
}

fn cancel_session(active: &ActiveSession) {
    active.cancelled.store(true, Ordering::SeqCst);
    if let Ok(session) = active.session.lock() {
        session.cancel();
    }
}

// ---------------------------------------------------------------------------
// Config: <config>/cli.json, the shared `voice.*` block
// ---------------------------------------------------------------------------

fn config_path() -> PathBuf {
    rally_util::Global::resolve().config.join("cli.json")
}

/// Strip `//` and `/* */` comments and trailing commas from JSONC text.
/// Same implementation as the TUI's `config::strip_jsonc`, so both clients
/// read `cli.json` identically.
fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        if c == ',' {
            // Drop trailing commas before `}` or `]`.
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn parse_jsonc(text: &str) -> Option<Value> {
    serde_json::from_str(&strip_jsonc(text)).ok()
}

/// Deep-merge `overlay` over `base` (objects recurse, anything else
/// replaces), matching how the TUI layers `RALLY_CLI_CONFIG_CONTENT`.
fn merge_values(base: &mut Value, overlay: Value) {
    match (base, overlay) {
        (Value::Object(base_map), Value::Object(overlay_map)) => {
            for (key, value) in overlay_map {
                match base_map.get_mut(&key) {
                    Some(existing) => merge_values(existing, value),
                    None => {
                        base_map.insert(key, value);
                    }
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}

/// The effective raw config plus a problem worth surfacing, if any. A
/// missing file is fine (defaults); an unparseable one is reported rather
/// than silently treated as empty, and is never overwritten by a save.
fn load_raw_config() -> (Value, Option<String>) {
    load_raw_config_at(&config_path())
}

fn load_raw_config_at(path: &Path) -> (Value, Option<String>) {
    let mut problem = None;
    let mut raw = match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Value::Object(Map::new()),
        Ok(text) => match parse_jsonc(&text).filter(Value::is_object) {
            Some(value) => value,
            None => {
                problem = Some(format!(
                    "{} is not a valid JSON object; voice settings cannot be read or saved until it is fixed",
                    path.display()
                ));
                Value::Object(Map::new())
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Value::Object(Map::new())
        }
        Err(error) => {
            problem = Some(format!("cannot read {}: {error}", path.display()));
            Value::Object(Map::new())
        }
    };
    if let Some(content) = rally_util::variable::env_var("CLI_CONFIG_CONTENT") {
        if let Some(extra) = parse_jsonc(&content) {
            merge_values(&mut raw, extra);
        }
    }
    (raw, problem)
}

/// The validated voice config. A bad `voice.*` block is an error naming the
/// key, never a silent fallback to defaults the user did not ask for.
fn load_voice_config() -> VoiceResult<VoiceConfig> {
    let (raw, problem) = load_raw_config();
    if let Some(problem) = problem {
        return Err(VoiceError::config(problem));
    }
    VoiceConfig::try_from_value(Some(&raw))
        .map_err(|error| VoiceError::config(format!("voice configuration: {error:#}")))
}

fn settings_payload(config: &VoiceConfig) -> VoiceSettingsPayload {
    VoiceSettingsPayload {
        selected_model: config.model.clone(),
        language: config.language.clone(),
        auto_send: config.auto_send,
    }
}

// --- comment-preserving `voice.<key>` edits ---------------------------------
//
// A small JSONC scanner, just enough to find the top-level `voice` object
// and one key inside it, then replace / insert / remove that entry in the
// original text. Everything else — comments, formatting, other keys,
// concurrent edits by the TUI — survives untouched. (The full jsonc-parser
// `modify` port lives in rally-config/rally-tui; pulling either crate into
// the standalone desktop shell for three keys is not worth its dependency
// tree, and this scanner is covered by the tests below.)

#[derive(Debug, Clone)]
struct ObjectEntry {
    key: String,
    key_start: usize,
    value_start: usize,
    value_end: usize,
    comma_after: Option<usize>,
}

#[derive(Debug)]
struct ObjectInfo {
    start: usize,
    /// Index of the closing `}`.
    close: usize,
    entries: Vec<ObjectEntry>,
}

/// Skip whitespace and `//` / `/* */` comments starting at `i`.
fn skip_ws_comments(bytes: &[u8], mut i: usize) -> usize {
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes[i..].starts_with(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i..].starts_with(b"/*") {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
        } else {
            return i;
        }
    }
}

/// End (exclusive) of the string starting at `i` (which must be `"`).
fn scan_string(bytes: &[u8], mut i: usize) -> Option<usize> {
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// End (exclusive) of the JSONC value starting at `i`.
fn scan_value(bytes: &[u8], i: usize) -> Option<usize> {
    match *bytes.get(i)? {
        b'"' => scan_string(bytes, i),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut j = i;
            while j < bytes.len() {
                match bytes[j] {
                    b'"' => j = scan_string(bytes, j)?,
                    b'/' if bytes[j..].starts_with(b"//") || bytes[j..].starts_with(b"/*") => {
                        j = skip_ws_comments(bytes, j);
                    }
                    b'{' | b'[' => {
                        depth += 1;
                        j += 1;
                    }
                    b'}' | b']' => {
                        depth -= 1;
                        j += 1;
                        if depth == 0 {
                            return Some(j);
                        }
                    }
                    _ => j += 1,
                }
            }
            None
        }
        _ => {
            // Number / true / false / null: runs to the next delimiter.
            let mut j = i;
            while j < bytes.len() {
                let c = bytes[j];
                if c.is_ascii_whitespace() || matches!(c, b',' | b'}' | b']') {
                    break;
                }
                if c == b'/' && (bytes[j..].starts_with(b"//") || bytes[j..].starts_with(b"/*")) {
                    break;
                }
                j += 1;
            }
            (j > i).then_some(j)
        }
    }
}

/// Parse the object starting at `start` (which must be `{`).
fn parse_object(text: &str, start: usize) -> Option<ObjectInfo> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'{') {
        return None;
    }
    let mut entries = Vec::new();
    let mut i = skip_ws_comments(bytes, start + 1);
    loop {
        match bytes.get(i) {
            Some(b'}') => return Some(ObjectInfo { start, close: i, entries }),
            Some(b'"') => {}
            _ => return None,
        }
        let key_start = i;
        let key_end = scan_string(bytes, i)?;
        let key: String = serde_json::from_str(&text[key_start..key_end]).ok()?;
        i = skip_ws_comments(bytes, key_end);
        if bytes.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws_comments(bytes, i + 1);
        let value_start = i;
        let value_end = scan_value(bytes, i)?;
        i = skip_ws_comments(bytes, value_end);
        let comma_after = if bytes.get(i) == Some(&b',') {
            let comma = i;
            i = skip_ws_comments(bytes, i + 1);
            Some(comma)
        } else {
            None
        };
        entries.push(ObjectEntry { key, key_start, value_start, value_end, comma_after });
        if comma_after.is_none() {
            // Only the closing brace may follow a comma-less entry.
            if bytes.get(i) == Some(&b'}') {
                return Some(ObjectInfo { start, close: i, entries });
            }
            return None;
        }
    }
}

/// Insert `"key": value` as a new entry of `object` in `text`.
fn insert_entry(text: &str, object: &ObjectInfo, entry: &str) -> String {
    match object.entries.last() {
        // After the last value: `, entry` also composes with an existing
        // trailing comma, which then trails the new entry instead.
        Some(last) => {
            let at = last.value_end;
            format!("{}, {entry}{}", &text[..at], &text[at..])
        }
        None => {
            let inner = &text[object.start + 1..object.close];
            let insertion = if inner.contains('\n') {
                format!("\n  {entry}\n")
            } else {
                format!(" {entry} ")
            };
            format!("{}{insertion}{}", &text[..object.close], &text[object.close..])
        }
    }
}

/// Remove `entries[index]` (and exactly one comma) from `text`.
fn remove_entry(text: &str, object: &ObjectInfo, index: usize) -> String {
    let entry = &object.entries[index];
    let (mut start, mut end) = if let Some(comma) = entry.comma_after {
        (entry.key_start, comma + 1)
    } else if index > 0 {
        // Last entry: the previous entry's comma goes with it.
        let comma = object.entries[index - 1].comma_after.unwrap_or(entry.key_start);
        (comma, entry.value_end)
    } else {
        (entry.key_start, entry.value_end)
    };
    // Tidy a whole-line entry: swallow its indentation and the newline, so
    // removal does not leave a blank line behind.
    let bytes = text.as_bytes();
    let mut line_start = start;
    while line_start > 0 && matches!(bytes[line_start - 1], b' ' | b'\t') {
        line_start -= 1;
    }
    if line_start == 0 || bytes[line_start - 1] == b'\n' {
        let mut line_end = end;
        while line_end < bytes.len() && matches!(bytes[line_end], b' ' | b'\t') {
            line_end += 1;
        }
        if line_end < bytes.len() && bytes[line_end] == b'\n' {
            start = line_start;
            end = line_end + 1;
        }
    }
    format!("{}{}", &text[..start], &text[end..])
}

/// Apply one `voice.<key> = value` change (`None` removes the key) to the
/// text of `cli.json`, preserving comments and every other key. The last
/// occurrence of a duplicated key is the effective one, so that is the one
/// replaced; removal deletes every occurrence.
fn edit_voice_key(text: &str, key: &str, value: Option<&Value>) -> VoiceResult<String> {
    let bytes = text.as_bytes();
    let root_start = skip_ws_comments(bytes, 0);
    let root = parse_object(text, root_start).ok_or_else(|| {
        VoiceError::config("cli.json is not a valid JSON object; fix it manually before saving voice settings")
    })?;
    let entry_text = |value: &Value| {
        format!(
            "{}: {}",
            serde_json::to_string(key).unwrap_or_else(|_| format!("\"{key}\"")),
            serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
        )
    };
    let Some(voice_entry) = root.entries.iter().rev().find(|entry| entry.key == "voice") else {
        // No voice block yet: removing a key is a no-op, setting one
        // creates the block.
        return Ok(match value {
            None => text.to_string(),
            Some(value) => insert_entry(text, &root, &format!("\"voice\": {{ {} }}", entry_text(value))),
        });
    };
    let (value_start, value_end) = (voice_entry.value_start, voice_entry.value_end);
    if text[value_start..value_end].trim() == "null" {
        // `voice: null` means "no voice settings"; replace it wholesale.
        return Ok(match value {
            None => text.to_string(),
            Some(value) => format!(
                "{}{{ {} }}{}",
                &text[..value_start],
                entry_text(value),
                &text[value_end..]
            ),
        });
    }
    if bytes[value_start] != b'{' {
        return Err(VoiceError::config(
            "voice in cli.json is not an object; fix it manually before saving voice settings",
        ));
    }
    let mut current = text.to_string();
    loop {
        let bytes = current.as_bytes();
        let root = parse_object(&current, skip_ws_comments(bytes, 0))
            .ok_or_else(|| VoiceError::config("cli.json could not be re-read while saving voice settings"))?;
        let voice_entry = root
            .entries
            .iter()
            .rev()
            .find(|entry| entry.key == "voice")
            .ok_or_else(|| VoiceError::config("voice block disappeared while saving voice settings"))?;
        let voice = parse_object(&current, voice_entry.value_start)
            .ok_or_else(|| VoiceError::config("voice in cli.json is not a valid object"))?;
        let existing = voice.entries.iter().rposition(|entry| entry.key == key);
        match (value, existing) {
            (Some(value), Some(index)) => {
                let entry = &voice.entries[index];
                let replacement = serde_json::to_string(value).unwrap_or_else(|_| "null".to_string());
                return Ok(format!(
                    "{}{replacement}{}",
                    &current[..entry.value_start],
                    &current[entry.value_end..]
                ));
            }
            (Some(value), None) => {
                return Ok(insert_entry(&current, &voice, &entry_text(value)));
            }
            (None, Some(index)) => {
                // Remove every occurrence, then look again.
                current = remove_entry(&current, &voice, index);
            }
            (None, None) => return Ok(current),
        }
    }
}

/// Persist `voice.*` changes with one atomic write. An existing file that
/// cannot be parsed is an error, never overwritten: its comments and
/// unrelated settings could not be kept. The file is re-read right before
/// editing so concurrent edits by other processes survive.
fn persist_voice_changes(changes: &[(&str, Option<Value>)]) -> VoiceResult<()> {
    persist_voice_changes_at(&config_path(), changes)
}

fn persist_voice_changes_at(path: &Path, changes: &[(&str, Option<Value>)]) -> VoiceResult<()> {
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => {
            if !text.trim().is_empty() && parse_jsonc(&text).is_none_or(|value| !value.is_object()) {
                return Err(VoiceError::config(format!(
                    "{} is not a valid JSON object; fix it manually before saving voice settings",
                    path.display()
                )));
            }
            Some(text)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(VoiceError::config(format!(
                "cannot read {}: {error}",
                path.display()
            )));
        }
    };
    let mut text = match existing {
        Some(text) if !text.trim().is_empty() => text,
        _ => {
            let mut fresh = serde_json::to_string_pretty(&serde_json::json!({ "$schema": SCHEMA_URL }))
                .unwrap_or_default();
            fresh.push('\n');
            fresh
        }
    };
    for (key, value) in changes {
        text = edit_voice_key(&text, key, value.as_ref())?;
    }
    // The result must parse and carry exactly the requested values before
    // anything touches disk.
    let parsed = parse_jsonc(&text)
        .filter(Value::is_object)
        .ok_or_else(|| VoiceError::config("voice settings edit produced invalid cli.json; nothing was saved"))?;
    for (key, value) in changes {
        let actual = parsed.get("voice").and_then(|voice| voice.get(key));
        let expected = value.as_ref();
        // A removed key may still be shadowed by RALLY_CLI_CONFIG_CONTENT at
        // read time, but in the file it must be gone.
        if actual != expected {
            return Err(VoiceError::config(format!(
                "voice settings edit did not apply voice.{key}; nothing was saved"
            )));
        }
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    write_atomic(path, text.as_bytes())
        .map_err(|error| VoiceError::config(format!("cannot save {}: {error}", path.display())))
}

/// Write via a sibling temp file + rename, private to the user (0600),
/// like the TUI's config persistence.
fn write_atomic(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path)
}

// ---------------------------------------------------------------------------
// Model state
// ---------------------------------------------------------------------------

/// Catalog + installed/selected state. `is_installed` hashes the whole
/// model file (that is what "installed" means: verified bytes), so callers
/// run this on a blocking thread, never the UI thread.
fn build_models_payload(downloading: Option<String>) -> VoiceModelsPayload {
    let (raw, problem) = load_raw_config();
    let (config, mut config_error) = match VoiceConfig::try_from_value(Some(&raw)) {
        Ok(config) => (config, problem),
        Err(error) => (
            VoiceConfig::from_value(Some(&raw)),
            Some(match problem {
                Some(problem) => format!("{problem}; voice configuration: {error:#}"),
                None => format!("voice configuration: {error:#}"),
            }),
        ),
    };
    if config.backend == Backend::Native && models::model(&config.model).is_err() {
        let note = format!(
            "voice.model {:?} is not a native catalog model ({})",
            config.model,
            models::catalog().iter().map(|spec| spec.id).collect::<Vec<_>>().join(", ")
        );
        config_error = Some(match config_error {
            Some(existing) => format!("{existing}; {note}"),
            None => note,
        });
    }
    let models = models::catalog()
        .iter()
        .map(|spec| VoiceModelPayload {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            filename: spec.filename.to_string(),
            bytes: spec.bytes,
            estimated_ram_mb: spec.estimated_ram_mb,
            engine: spec.engine.to_string(),
            languages: spec.languages.iter().map(|code| code.to_string()).collect(),
            licence: spec.licence.to_string(),
            recommended: spec.recommended,
            speed_label: spec.speed_label.to_string(),
            quality_label: spec.quality_label.to_string(),
            darija_note: spec.darija_note.to_string(),
            installed: models::is_installed(spec.id),
            selected: config.backend == Backend::Native && config.model == spec.id,
        })
        .collect();
    let candidates = models::candidates()
        .iter()
        .map(|spec| VoiceCandidatePayload {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            kind: spec.kind.to_string(),
            engine: spec.engine.to_string(),
            languages: spec.languages.iter().map(|code| code.to_string()).collect(),
            licence: spec.licence.to_string(),
            status_note: spec.status_note.to_string(),
            size_label: spec.size_label.to_string(),
            installable: false,
        })
        .collect();
    VoiceModelsPayload {
        models,
        candidates,
        selected_model: config.model.clone(),
        language: config.language.clone(),
        auto_send: config.auto_send,
        backend: config.backend.as_str().to_string(),
        native_available: rally_voice::native::available(),
        model_dir: config.model_dir.as_ref().map(|dir| dir.display().to_string()),
        downloading,
        config_error,
    }
}

async fn run_blocking<T, F>(work: F) -> VoiceResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> VoiceResult<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| VoiceError::other(format!("voice task failed: {error}")))?
}

/// `voice_models` — catalog with verified installed state, the selected
/// model, language and auto-send. Read-only; downloads nothing.
#[tauri::command]
pub async fn voice_models(state: State<'_, VoiceState>) -> VoiceResult<VoiceModelsPayload> {
    let downloading = state.lock().download.as_ref().map(|(id, _)| id.clone());
    run_blocking(move || Ok(build_models_payload(downloading))).await
}

/// `voice_model_download` — explicitly download and install one model,
/// emitting `voice-model-download` progress events. Only ever called after
/// the Settings confirmation; nothing in this module downloads implicitly.
/// Resolves with the refreshed model state.
#[tauri::command]
pub async fn voice_model_download(
    app: AppHandle,
    state: State<'_, VoiceState>,
    id: String,
) -> VoiceResult<VoiceModelsPayload> {
    models::model(&id).map_err(|error| VoiceError::other(format!("{error:#}")))?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut inner = state.lock();
        if let Some((running, _)) = &inner.download {
            return Err(VoiceError::busy(format!(
                "voice model {running} is already downloading"
            )));
        }
        inner.download = Some((id.clone(), Arc::clone(&cancel)));
    }
    let state: VoiceState = (*state).clone();
    let download_id = id.clone();
    let download_cancel = Arc::clone(&cancel);
    let result = run_blocking(move || {
        let mut last_received = 0u64;
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        let progress_app = app.clone();
        let progress_id = download_id.clone();
        let outcome = models::download(&download_id, &download_cancel, move |progress| {
            let payload = match progress {
                DownloadProgress::Downloading { received, total } => {
                    // One event per 64 KiB chunk would flood the webview;
                    // ~1 MiB or 150 ms is plenty for a progress bar.
                    if received < total
                        && received.saturating_sub(last_received) < 1024 * 1024
                        && last_emit.elapsed() < Duration::from_millis(150)
                    {
                        return;
                    }
                    last_received = received;
                    last_emit = Instant::now();
                    DownloadProgressPayload {
                        model: progress_id.clone(),
                        kind: "downloading".to_string(),
                        received: Some(received),
                        total: Some(total),
                        message: None,
                    }
                }
                DownloadProgress::Verifying => DownloadProgressPayload {
                    model: progress_id.clone(),
                    kind: "verifying".to_string(),
                    received: None,
                    total: None,
                    message: None,
                },
                DownloadProgress::Installed => DownloadProgressPayload {
                    model: progress_id.clone(),
                    kind: "installed".to_string(),
                    received: None,
                    total: None,
                    message: None,
                },
                DownloadProgress::Cancelled => DownloadProgressPayload {
                    model: progress_id.clone(),
                    kind: "cancelled".to_string(),
                    received: None,
                    total: None,
                    message: None,
                },
            };
            let _ = progress_app.emit(DOWNLOAD_EVENT, payload);
        });
        Ok(match outcome {
            Ok(_) => Ok(build_models_payload(None)),
            Err(error) => Err(format!("{error:#}")),
        })
    })
    .await;
    {
        let mut inner = state.lock();
        if inner.download.as_ref().is_some_and(|(running, _)| running == &id) {
            inner.download = None;
        }
    }
    match result {
        Ok(Ok(payload)) => Ok(payload),
        Ok(Err(message)) => {
            if cancel.load(Ordering::SeqCst) {
                Err(VoiceError::cancelled("voice model download cancelled"))
            } else {
                Err(VoiceError::other(message))
            }
        }
        Err(error) => Err(error),
    }
}

/// `voice_model_download_cancel` — stop the download in flight, if any.
/// Returns whether one was running. Nothing partial is installed.
#[tauri::command]
pub fn voice_model_download_cancel(state: State<'_, VoiceState>) -> bool {
    match &state.lock().download {
        Some((_, cancel)) => {
            cancel.store(true, Ordering::SeqCst);
            true
        }
        None => false,
    }
}

/// `voice_model_remove` — remove an installed model from disk. Removing a
/// model that is not installed is a no-op. Resolves with refreshed state;
/// if the selected model was removed, dictation reports `no_model` until
/// another model is installed and selected.
#[tauri::command]
pub async fn voice_model_remove(
    state: State<'_, VoiceState>,
    id: String,
) -> VoiceResult<VoiceModelsPayload> {
    models::model(&id).map_err(|error| VoiceError::other(format!("{error:#}")))?;
    if state.lock().download.as_ref().is_some_and(|(running, _)| running == &id) {
        return Err(VoiceError::busy(format!(
            "voice model {id} is downloading; cancel the download before removing it"
        )));
    }
    let was_selected = load_voice_config()
        .map(|config| config.backend == Backend::Native && config.model == id)
        .unwrap_or(false);
    let state: VoiceState = (*state).clone();
    let payload = run_blocking(move || {
        models::remove(&id).map_err(|error| VoiceError::other(format!("{error:#}")))?;
        Ok(build_models_payload(None))
    })
    .await?;
    if was_selected {
        // A recording on the removed model must not deliver afterwards.
        state.cancel_active();
    }
    Ok(payload)
}

/// `voice_model_select` — use an installed, verified model for dictation.
/// Persists `voice.backend = "native"`, `voice.model = id` and clears a
/// legacy/custom `voice.modelDir` in one write (same as the TUI), so the
/// next recording cannot keep using the external worker or directory.
#[tauri::command]
pub async fn voice_model_select(
    state: State<'_, VoiceState>,
    id: String,
) -> VoiceResult<VoiceModelsPayload> {
    models::model(&id).map_err(|error| VoiceError::other(format!("{error:#}")))?;
    let state: VoiceState = (*state).clone();
    let payload = run_blocking(move || {
        models::verify(&id).map_err(|error| {
            VoiceError::no_model(format!(
                "no voice model installed: {id} is not installed and verified ({error:#})"
            ))
        })?;
        persist_voice_changes(&[
            ("backend", Some(Value::String("native".to_string()))),
            ("model", Some(Value::String(id.clone()))),
            ("modelDir", None),
        ])?;
        Ok(build_models_payload(None))
    })
    .await?;
    state.cancel_active();
    Ok(payload)
}

/// `voice_set_language` — persist `voice.language` (`auto`, `en`, `ar`,
/// `fr`; Darija is transcribed as `ar`).
#[tauri::command]
pub fn voice_set_language(
    state: State<'_, VoiceState>,
    language: String,
) -> VoiceResult<VoiceSettingsPayload> {
    if !rally_voice::config::LANGUAGES.contains(&language.as_str()) {
        return Err(VoiceError::config(format!(
            "voice.language: expected one of {}, got {language:?}",
            rally_voice::config::LANGUAGES.join(", ")
        )));
    }
    persist_voice_changes(&[("language", Some(Value::String(language)))])?;
    // The next dictation must not deliver a result from a worker still
    // using the old language.
    state.cancel_active();
    Ok(settings_payload(&load_voice_config()?))
}

/// `voice_set_auto_send` — persist `voice.autoSend`. Captured per recording
/// at start, so changing it never flips an in-flight dictation.
#[tauri::command]
pub fn voice_set_auto_send(enabled: bool) -> VoiceResult<VoiceSettingsPayload> {
    persist_voice_changes(&[("autoSend", Some(Value::Bool(enabled)))])?;
    Ok(settings_payload(&load_voice_config()?))
}

// ---------------------------------------------------------------------------
// Dictation
// ---------------------------------------------------------------------------

/// The part of the voice config the warm worker depends on. `autoSend` is
/// decided per delivery, so flipping it must not throw the warm worker (and
/// its loaded model) away. Same normalisation as the TUI.
fn service_key(config: &VoiceConfig) -> VoiceConfig {
    let mut key = config.clone();
    key.auto_send = false;
    key
}

/// Why dictation cannot start on the native backend, when it cannot.
/// Checked before the microphone opens; never downloads anything.
fn native_start_blocker(config: &VoiceConfig) -> Option<VoiceError> {
    if config.backend != Backend::Native {
        return None;
    }
    if !rally_voice::native::available() {
        return Some(VoiceError::unavailable(
            "native speech-to-text is not available in this rally build; rebuild with the native-stt feature or set voice.backend to \"python\"",
        ));
    }
    let spec = match models::model(&config.model) {
        Ok(spec) => spec,
        Err(_) => {
            return Some(VoiceError::no_model(format!(
                "no voice model installed: voice.model {:?} is not a native catalog model (see `rally voice list`)",
                config.model
            )));
        }
    };
    let path = match &config.model_dir {
        Some(dir) => dir.join(spec.filename),
        None => match models::model_path(spec.id) {
            Ok(path) => path,
            Err(error) => return Some(VoiceError::other(format!("{error:#}"))),
        },
    };
    if !path.is_file() {
        return Some(VoiceError::no_model(format!(
            "no voice model installed: selected model `{}` is not installed at {}",
            spec.id,
            path.display()
        )));
    }
    None
}

/// Classify a `Service::start` failure. The pre-check above normally
/// catches a missing model first; this covers the race where the file
/// disappears between the check and the worker preflight.
fn classify_start_error(config: &VoiceConfig, message: String) -> VoiceError {
    if config.backend == Backend::Native && message.contains("is not installed") {
        VoiceError::no_model(format!("no voice model installed: {message}"))
    } else {
        VoiceError::other(message)
    }
}

fn dictation_payload(active: &ActiveSession, kind: &str) -> DictationEventPayload {
    DictationEventPayload {
        session: active.id,
        kind: kind.to_string(),
        level: None,
        text: None,
        message: None,
        auto_send: active.auto_send,
    }
}

/// Forward one session's events to the webview until its terminal event.
/// Stale-id safe: if the active slot no longer holds this session (it was
/// superseded), the pump exits silently and emits nothing. Cancel wins: a
/// cancelled session reports `cancelled` exactly once and a queued
/// transcript is never emitted.
fn spawn_event_pump(
    state: VoiceState,
    active: ActiveSession,
    emit: impl Fn(DictationEventPayload) + Send + 'static,
) {
    let pump_state = state.clone();
    let pump_active = active.clone();
    let spawned = std::thread::Builder::new()
        .name(format!("rally-desktop-voice-{}", active.id))
        .spawn(move || {
            let state = pump_state;
            let active = pump_active;
            loop {
            {
                let inner = state.lock();
                if inner.active.as_ref().map(|current| current.id) != Some(active.id) {
                    return;
                }
            }
            let event = active
                .session
                .lock()
                .ok()
                .and_then(|session| session.try_recv());
            match event {
                Some(event) if event.session == active.id => {
                    let (mut payload, terminal) = match event.kind {
                        EventKind::Started => (dictation_payload(&active, "started"), false),
                        EventKind::Level(level) => {
                            let mut payload = dictation_payload(&active, "level");
                            payload.level = Some(level.clamp(0.0, 1.0));
                            (payload, false)
                        }
                        EventKind::Transcribing => {
                            (dictation_payload(&active, "transcribing"), false)
                        }
                        EventKind::Transcript(text) => {
                            let mut payload = dictation_payload(&active, "transcript");
                            payload.text = Some(text);
                            (payload, true)
                        }
                        EventKind::NoSpeech => (dictation_payload(&active, "no_speech"), true),
                        EventKind::Cancelled => (dictation_payload(&active, "cancelled"), true),
                        EventKind::Error(message) => {
                            let mut payload = dictation_payload(&active, "error");
                            payload.message = Some(message);
                            (payload, true)
                        }
                    };
                    if active.cancelled.load(Ordering::SeqCst) && payload.kind != "cancelled" {
                        // Cancel was requested while this event was queued:
                        // discard whatever it was (transcript included).
                        payload = dictation_payload(&active, "cancelled");
                        clear_active(&state, active.id);
                        emit(payload);
                        return;
                    }
                    if terminal {
                        // Clear before emitting, so a frontend that starts
                        // a new dictation on the transcript never sees busy.
                        clear_active(&state, active.id);
                    }
                    emit(payload);
                    if terminal {
                        return;
                    }
                }
                Some(_) => {
                    // Another session's event can never arrive here; ignore
                    // defensively rather than delivering it.
                }
                None => {
                    if active.cancelled.load(Ordering::SeqCst) {
                        clear_active(&state, active.id);
                        emit(dictation_payload(&active, "cancelled"));
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            }
        });
    if spawned.is_err() {
        // No pump means no events would ever arrive; cancel rather than
        // leave a recording nobody can finish.
        cancel_session(&active);
        clear_active(&state, active.id);
    }
}

fn clear_active(state: &VoiceState, session_id: u64) {
    let mut inner = state.lock();
    if inner.active.as_ref().map(|current| current.id) == Some(session_id) {
        inner.active = None;
    }
}

/// Start one dictation. Split from the Tauri command so the lifecycle logic
/// stays testable without a webview.
fn start_dictation(
    state: &VoiceState,
    emit: impl Fn(DictationEventPayload) + Send + 'static,
) -> VoiceResult<DictationStartedPayload> {
    let config = load_voice_config()?;
    if let Some(blocker) = native_start_blocker(&config) {
        return Err(blocker);
    }
    let service = {
        let mut inner = state.lock();
        if inner.active.is_some() {
            return Err(VoiceError::busy("a dictation session is already active"));
        }
        let key = service_key(&config);
        match &inner.service {
            Some((cached_key, service)) if *cached_key == key => service.clone(),
            _ => {
                let service = rally_voice::Service::new(config.clone());
                inner.service = Some((key, service.clone()));
                service
            }
        }
    };
    // Capture spawn can block briefly opening the microphone; do it without
    // holding the state lock so cancel/settings stay responsive.
    let session = service
        .start()
        .map_err(|error| classify_start_error(&config, format!("{error:#}")))?;
    let active = ActiveSession {
        id: session.id(),
        session: Arc::new(Mutex::new(session)),
        auto_send: config.auto_send,
        cancelled: Arc::new(AtomicBool::new(false)),
    };
    {
        let mut inner = state.lock();
        if inner.active.is_some() {
            // Lost a race with another start: discard this recording.
            cancel_session(&active);
            return Err(VoiceError::busy("a dictation session is already active"));
        }
        inner.active = Some(active.clone());
    }
    let started = DictationStartedPayload { session: active.id, auto_send: active.auto_send };
    spawn_event_pump(state.clone(), active, emit);
    Ok(started)
}

/// `voice_dictation_start` — begin recording. Fails with kind `no_model`
/// when no usable model is installed (the GUI then notifies and offers
/// Settings; nothing is downloaded), `busy` when a session is already
/// active, `config` for a bad `voice.*` block. Events arrive on
/// `voice-dictation`.
#[tauri::command]
pub async fn voice_dictation_start(
    app: AppHandle,
    state: State<'_, VoiceState>,
) -> VoiceResult<DictationStartedPayload> {
    let state: VoiceState = (*state).clone();
    run_blocking(move || {
        start_dictation(&state, move |payload| {
            let _ = app.emit(DICTATION_EVENT, payload);
        })
    })
    .await
}

/// `voice_dictation_finish` — stop capturing and transcribe what was heard.
/// Pass the session id from `voice_dictation_start` (or `null` for the
/// current session); a stale id is a no-op returning `false`.
#[tauri::command]
pub fn voice_dictation_finish(state: State<'_, VoiceState>, session: Option<u64>) -> bool {
    let active = state.lock().active.clone();
    match active {
        Some(active) if session.is_none_or(|id| id == active.id) => {
            if let Ok(session) = active.session.lock() {
                session.finish();
            }
            true
        }
        _ => false,
    }
}

/// `voice_dictation_cancel` — discard the recording (or an in-flight
/// transcription). Cancel wins over finish: the terminal event is
/// `cancelled` and no transcript is delivered. A stale id returns `false`.
#[tauri::command]
pub fn voice_dictation_cancel(state: State<'_, VoiceState>, session: Option<u64>) -> bool {
    let active = state.lock().active.clone();
    match active {
        Some(active) if session.is_none_or(|id| id == active.id) => {
            cancel_session(&active);
            true
        }
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn voice_value(text: &str, key: &str) -> Option<Value> {
        parse_jsonc(text)
            .and_then(|value| value.get("voice").and_then(|voice| voice.get(key)).cloned())
    }

    #[test]
    fn strip_jsonc_keeps_strings_and_drops_comments() {
        let value = parse_jsonc("{\n // c\n \"a\": 1, /* x */ \"b\": \"//no\",\n}").unwrap();
        assert_eq!(value["a"], 1);
        assert_eq!(value["b"], "//no");
    }

    #[test]
    fn edit_replaces_value_and_preserves_comments_and_other_keys() {
        let src = "{\n  // my theme\n  \"theme\": { \"name\": \"nord\" },\n  \"voice\": { \"language\": \"auto\", \"model\": \"base\" }, /* keep */\n  \"animations\": true\n}\n";
        let out = edit_voice_key(src, "language", Some(&Value::String("ar".into()))).unwrap();
        assert!(out.contains("// my theme") && out.contains("/* keep */"), "{out}");
        assert_eq!(voice_value(&out, "language"), Some(Value::String("ar".into())));
        assert_eq!(voice_value(&out, "model"), Some(Value::String("base".into())));
        assert_eq!(parse_jsonc(&out).unwrap()["theme"]["name"], "nord");
        assert_eq!(parse_jsonc(&out).unwrap()["animations"], true);
    }

    #[test]
    fn edit_inserts_into_existing_voice_block() {
        let src = "{\n  \"voice\": {\n    \"model\": \"base\"\n  }\n}\n";
        let out = edit_voice_key(src, "autoSend", Some(&Value::Bool(true))).unwrap();
        assert_eq!(voice_value(&out, "autoSend"), Some(Value::Bool(true)));
        assert_eq!(voice_value(&out, "model"), Some(Value::String("base".into())));
    }

    #[test]
    fn edit_inserts_into_empty_voice_block_and_creates_missing_block() {
        let out = edit_voice_key("{ \"voice\": {} }", "language", Some(&Value::String("fr".into()))).unwrap();
        assert_eq!(voice_value(&out, "language"), Some(Value::String("fr".into())));

        let out = edit_voice_key("{\n  \"animations\": false\n}\n", "model", Some(&Value::String("tiny".into()))).unwrap();
        assert_eq!(voice_value(&out, "model"), Some(Value::String("tiny".into())));
        assert_eq!(parse_jsonc(&out).unwrap()["animations"], false);

        let out = edit_voice_key("{}", "model", Some(&Value::String("tiny".into()))).unwrap();
        assert_eq!(voice_value(&out, "model"), Some(Value::String("tiny".into())));
    }

    #[test]
    fn edit_removes_key_and_tolerates_absent_key() {
        let src = "{\n  \"voice\": {\n    \"backend\": \"native\",\n    \"modelDir\": \"/tmp/models\",\n    \"model\": \"base\"\n  }\n}\n";
        let out = edit_voice_key(src, "modelDir", None).unwrap();
        assert_eq!(voice_value(&out, "modelDir"), None);
        assert_eq!(voice_value(&out, "model"), Some(Value::String("base".into())));
        assert!(!out.contains("modelDir"), "{out}");

        // Removing the last entry, and removing a key that is not there.
        let out = edit_voice_key(&out, "model", None).unwrap();
        assert_eq!(voice_value(&out, "model"), None);
        assert_eq!(voice_value(&out, "backend"), Some(Value::String("native".into())));
        let same = edit_voice_key(&out, "modelDir", None).unwrap();
        assert_eq!(same, out);
        // No voice block at all: removal is a no-op.
        assert_eq!(edit_voice_key("{}", "model", None).unwrap(), "{}");
    }

    #[test]
    fn edit_handles_braces_and_comments_inside_strings() {
        let src = "{ \"voice\": { \"device\": \"hw:{0} // not a comment\", \"language\": \"en\" } }";
        let out = edit_voice_key(src, "language", Some(&Value::String("ar".into()))).unwrap();
        assert_eq!(voice_value(&out, "language"), Some(Value::String("ar".into())));
        assert_eq!(
            voice_value(&out, "device"),
            Some(Value::String("hw:{0} // not a comment".into()))
        );
    }

    #[test]
    fn edit_replaces_null_voice_and_rejects_non_object_voice() {
        let out = edit_voice_key("{ \"voice\": null }", "model", Some(&Value::String("base".into()))).unwrap();
        assert_eq!(voice_value(&out, "model"), Some(Value::String("base".into())));

        let error = edit_voice_key("{ \"voice\": \"native\" }", "model", Some(&Value::String("base".into())))
            .unwrap_err();
        assert_eq!(error.kind, "config");
    }

    #[test]
    fn edit_uses_last_duplicate_and_removes_every_duplicate() {
        let src = "{ \"voice\": { \"model\": \"tiny\", \"model\": \"base\" } }";
        let out = edit_voice_key(src, "model", Some(&Value::String("small".into()))).unwrap();
        assert_eq!(voice_value(&out, "model"), Some(Value::String("small".into())));
        let out = edit_voice_key(src, "model", None).unwrap();
        assert_eq!(voice_value(&out, "model"), None);
        assert!(!out.contains("\"model\""), "{out}");
    }

    fn temp_config(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rally-desktop-voice-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("cli.json")
    }

    #[test]
    fn persist_creates_file_with_schema_and_applies_many_changes() {
        let path = temp_config("create");
        persist_voice_changes_at(
            &path,
            &[
                ("backend", Some(Value::String("native".into()))),
                ("model", Some(Value::String("base".into()))),
                ("modelDir", None),
            ],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let parsed = parse_jsonc(&text).unwrap();
        assert_eq!(parsed["$schema"], SCHEMA_URL);
        assert_eq!(parsed["voice"]["backend"], "native");
        assert_eq!(parsed["voice"]["model"], "base");
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn persist_preserves_existing_config_and_refuses_invalid_file() {
        let path = temp_config("preserve");
        std::fs::write(&path, "{\n  // keep me\n  \"animations\": true,\n  \"voice\": { \"language\": \"en\" }\n}\n").unwrap();
        persist_voice_changes_at(&path, &[("language", Some(Value::String("ar".into())))])
            .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// keep me"), "{text}");
        assert_eq!(parse_jsonc(&text).unwrap()["animations"], true);
        assert_eq!(voice_value(&text, "language"), Some(Value::String("ar".into())));

        std::fs::write(&path, "{ not json").unwrap();
        let error = persist_voice_changes_at(
            &path,
            &[("language", Some(Value::String("fr".into())))],
        )
        .unwrap_err();
        assert_eq!(error.kind, "config");
        // The broken file is left exactly as it was.
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
    }

    #[test]
    fn missing_native_model_is_a_no_model_error() {
        let dir = std::env::temp_dir().join(format!("rally-desktop-voice-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = VoiceConfig::from_value(None);
        config.backend = Backend::Native;
        config.model = "base".to_string();
        config.model_dir = Some(dir);
        if rally_voice::native::available() {
            let blocker = native_start_blocker(&config).expect("missing model must block");
            assert_eq!(blocker.kind, "no_model");
            assert!(blocker.message.starts_with("no voice model installed"), "{}", blocker.message);
        }
        // An unknown model id is also no_model, never a generic failure.
        config.model = "large".to_string();
        if rally_voice::native::available() {
            assert_eq!(native_start_blocker(&config).unwrap().kind, "no_model");
        }
        // The Python backend has its own model handling: no blocker here.
        config.backend = Backend::Python;
        assert!(native_start_blocker(&config).is_none());
    }

    #[test]
    fn start_error_classification_keeps_no_model_distinguishable() {
        let mut config = VoiceConfig::from_value(None);
        config.backend = Backend::Native;
        let error = classify_start_error(
            &config,
            "voice model 'base' is not installed at /x; run `rally voice download base --yes`".into(),
        );
        assert_eq!(error.kind, "no_model");
        let error = classify_start_error(&config, "arecord: no such device".into());
        assert_eq!(error.kind, "error");
        config.backend = Backend::Python;
        let error = classify_start_error(&config, "model is not installed".into());
        assert_eq!(error.kind, "error");
    }
}
