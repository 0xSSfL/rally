//! Voice dictation settings: environment defaults, overridden by `voice.*` in the rally config.
//!
//! Every numeric setting has an explicit range (the constants below).
//! [`Config::from_value`] stays lenient for compatibility: a missing, mistyped
//! or out-of-range key leaves the default in place. [`Config::try_from_value`]
//! is the strict variant for the UI: it names the offending key instead of
//! silently accepting a bad bound.

use std::path::{Path, PathBuf};

use serde_json::Value;

use rally_util::global::{Global, os_home};

/// Default speech-to-text model: multilingual `base`.
pub const DEFAULT_MODEL: &str = "base";

/// Which speech-to-text backend runs.
///
/// [`Backend::Native`] is the default: whisper.cpp runs inside rally's own
/// warm helper process (see [`crate::native`]). [`Backend::Python`] is the
/// explicit compatibility backend for an external `voice_agent` worker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Backend {
    #[default]
    Native,
    Python,
}

impl Backend {
    /// The value stored in `voice.backend`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Python => "python",
        }
    }

    /// Parse a `voice.backend` value; unknown names are `None`.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "native" => Some(Self::Native),
            "python" => Some(Self::Python),
            _ => None,
        }
    }
}

impl std::fmt::Display for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Accepted values of `voice.language`.
pub const LANGUAGES: [&str; 4] = ["auto", "en", "ar", "fr"];

/// Default `voice.language`: let whisper detect the language.
pub const LANGUAGE_AUTO: &str = "auto";

/// Accepted range of `voice.threads`.
pub const THREADS_MIN: u32 = 1;
pub const THREADS_MAX: u32 = 64;

/// Default decoding threads: four at most, never more than the machine has.
pub fn default_threads() -> u32 {
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .clamp(THREADS_MIN as usize, 4) as u32
}

/// Accepted range of `voice.thresholdDb`, in dBFS.
pub const THRESHOLD_DB_MIN: f64 = -120.0;
pub const THRESHOLD_DB_MAX: f64 = 0.0;

/// Largest accepted `voice.silenceMs`. 0 is allowed and means "manual finish".
pub const SILENCE_MS_MAX: u64 = 600_000;

/// Accepted range of `voice.noSpeechMs`.
pub const NO_SPEECH_MS_MIN: u64 = 1;
pub const NO_SPEECH_MS_MAX: u64 = 600_000;

/// Accepted range of `voice.maxMs`; it is the wall guard and may not be 0.
pub const MAX_MS_MIN: u64 = 1;
pub const MAX_MS_MAX: u64 = 3_600_000;

/// Accepted range of `voice.startupTimeoutMs`.
pub const STARTUP_TIMEOUT_MS_MIN: u64 = 1;
pub const STARTUP_TIMEOUT_MS_MAX: u64 = 600_000;

/// Accepted range of `voice.transcriptionTimeoutMs`.
pub const TRANSCRIPTION_TIMEOUT_MS_MIN: u64 = 1;
pub const TRANSCRIPTION_TIMEOUT_MS_MAX: u64 = 3_600_000;

/// Accepted range of `voice.captureTimeoutMs`; 0 would disable the read deadline.
pub const CAPTURE_TIMEOUT_MS_MIN: u64 = 1;
pub const CAPTURE_TIMEOUT_MS_MAX: u64 = 60_000;

/// Largest accepted `voice.idleTimeoutMs`. 0 disables the idle shutdown.
pub const IDLE_TIMEOUT_MS_MAX: u64 = 3_600_000;

/// Everything the capture, VAD and STT stages need.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Dictation is on by default; `voice.enabled: false` is the explicit
    /// opt-out. There is no enable flag to set before the mic key works.
    pub enabled: bool,
    /// Which speech-to-text backend runs: the native helper by default.
    pub backend: Backend,
    /// Language hint for the native backend: `auto`, `en`, `ar` or `fr`.
    pub language: String,
    /// Decoding threads for the native backend, `1..=64`.
    pub threads: u32,
    /// Python interpreter that hosts the STT worker (compatibility backend).
    pub python: PathBuf,
    /// Directory holding the `voice_agent` package (`PYTHONPATH`), when using
    /// the external worker; nothing is discovered automatically.
    pub source_dir: Option<PathBuf>,
    /// Whisper model id (native) or model name passed to the Python worker.
    pub model: String,
    /// Optional directory holding the model weights.
    pub model_dir: Option<PathBuf>,
    /// Hand the transcript to the editor without the user pressing a key.
    pub auto_send: bool,
    /// dBFS at or above which a chunk counts as speech.
    pub threshold_db: f64,
    /// Trailing silence (ms) that ends an utterance that already had speech.
    /// 0 disables trailing-silence detection: the user finishes manually.
    pub silence_ms: u64,
    /// How long (ms) to wait for any speech before giving up.
    pub no_speech_ms: u64,
    /// Hard cap (ms) on one utterance; always enforced, manual mode included.
    pub max_ms: u64,
    /// ALSA device passed to `arecord -D`.
    pub device: Option<String>,
    /// Keep the recorded WAV after transcription (debugging).
    pub keep_wav: bool,
    /// Where WAV files go; defaults to `<cache>/voice`.
    pub wav_dir: Option<PathBuf>,
    /// Deadline (ms) for the STT worker to start and report ready.
    pub startup_timeout_ms: u64,
    /// Deadline (ms) for one transcription request, including waiting for the
    /// worker to become free.
    pub transcription_timeout_ms: u64,
    /// Deadline (ms) for one microphone read before capture is reported as
    /// stalled. It is enforced by the capture loop, independently of whether
    /// audio data arrives.
    pub capture_timeout_ms: u64,
    /// How long (ms) the warm STT worker may sit idle before it is released;
    /// 0 keeps it for the life of the service.
    pub idle_timeout_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        let home = os_home();
        let mut config = Self::plain();
        // The old Python inputs stay explicit: setting one of them (in the
        // environment or in the config file) selects the compatibility
        // backend, but nothing is ever discovered on its own.
        let mut legacy_python = false;
        if let Some(python) = env_path("RALLY_VOICE_PYTHON", &home) {
            config.python = python;
            legacy_python = true;
        }
        if let Some(dir) = env_path("RALLY_VOICE_SOURCE", &home) {
            config.source_dir = Some(dir);
            legacy_python = true;
        }
        if legacy_python {
            config.backend = Backend::Python;
        }
        if let Some(dir) = env_path("RALLY_VOICE_MODEL_DIR", &home) {
            config.model_dir = Some(dir);
        }
        if let Some(model) = env_string("RALLY_VOICE_MODEL") {
            config.model = model;
        }
        config
    }
}

impl Config {
    /// Deterministic defaults with no environment or user config applied.
    fn plain() -> Self {
        Self {
            enabled: true,
            backend: Backend::Native,
            language: LANGUAGE_AUTO.to_string(),
            threads: default_threads(),
            python: PathBuf::from("python3"),
            source_dir: None,
            model: DEFAULT_MODEL.to_string(),
            model_dir: None,
            auto_send: false,
            threshold_db: -40.0,
            silence_ms: 900,
            no_speech_ms: 6_000,
            max_ms: 30_000,
            device: None,
            keep_wav: false,
            wav_dir: None,
            startup_timeout_ms: 30_000,
            transcription_timeout_ms: 60_000,
            capture_timeout_ms: 2_000,
            idle_timeout_ms: 0,
        }
    }

    /// Start from [`Default`] and apply the `voice.*` keys of `value`.
    ///
    /// `value` is the whole rally config object; only `voice` is read. Missing,
    /// mistyped or out-of-range keys leave the default in place.
    pub fn from_value(value: Option<&Value>) -> Self {
        let mut config = Self::default();
        let Some(voice) = value.and_then(|value| value.get("voice")) else {
            return config;
        };
        let home = os_home();
        if let Some(python) = voice.get("python").and_then(Value::as_str) {
            if !python.is_empty() {
                config.python = expand_tilde_in(Path::new(python), &home);
            }
        }
        if let Some(dir) = voice.get("sourceDir").and_then(Value::as_str) {
            config.source_dir = Some(expand_tilde_in(Path::new(dir), &home));
        }
        // An explicit `voice.backend` always wins; the old Python inputs
        // select the compatibility backend only when it is absent.
        let explicit = voice
            .get("backend")
            .and_then(Value::as_str)
            .and_then(Backend::parse);
        if let Some(backend) = explicit {
            config.backend = backend;
        } else {
            let legacy_python = voice
                .get("python")
                .and_then(Value::as_str)
                .is_some_and(|python| !python.is_empty())
                || voice.get("sourceDir").is_some_and(Value::is_string);
            if legacy_python {
                config.backend = Backend::Python;
            }
        }
        if let Some(language) = voice.get("language").and_then(Value::as_str) {
            if LANGUAGES.contains(&language) {
                config.language = language.to_string();
            }
        }
        config.threads = u64_or(
            voice,
            "threads",
            u64::from(config.threads),
            u64::from(THREADS_MIN),
            u64::from(THREADS_MAX),
        ) as u32;
        if let Some(model) = voice.get("model").and_then(Value::as_str) {
            if !model.trim().is_empty() {
                config.model = model.to_string();
            }
        }
        if let Some(dir) = voice.get("modelDir").and_then(Value::as_str) {
            config.model_dir = Some(expand_tilde_in(Path::new(dir), &home));
        }
        if let Some(enabled) = voice.get("enabled").and_then(Value::as_bool) {
            config.enabled = enabled;
        }
        if let Some(auto_send) = voice.get("autoSend").and_then(Value::as_bool) {
            config.auto_send = auto_send;
        }
        if let Some(threshold) = voice.get("thresholdDb").and_then(Value::as_f64) {
            if within(threshold, THRESHOLD_DB_MIN, THRESHOLD_DB_MAX) {
                config.threshold_db = threshold;
            }
        }
        config.silence_ms = u64_or(voice, "silenceMs", config.silence_ms, 0, SILENCE_MS_MAX);
        config.no_speech_ms = u64_or(
            voice,
            "noSpeechMs",
            config.no_speech_ms,
            NO_SPEECH_MS_MIN,
            NO_SPEECH_MS_MAX,
        );
        config.max_ms = u64_or(voice, "maxMs", config.max_ms, MAX_MS_MIN, MAX_MS_MAX);
        config.startup_timeout_ms = u64_or(
            voice,
            "startupTimeoutMs",
            config.startup_timeout_ms,
            STARTUP_TIMEOUT_MS_MIN,
            STARTUP_TIMEOUT_MS_MAX,
        );
        config.transcription_timeout_ms = u64_or(
            voice,
            "transcriptionTimeoutMs",
            config.transcription_timeout_ms,
            TRANSCRIPTION_TIMEOUT_MS_MIN,
            TRANSCRIPTION_TIMEOUT_MS_MAX,
        );
        config.capture_timeout_ms = u64_or(
            voice,
            "captureTimeoutMs",
            config.capture_timeout_ms,
            CAPTURE_TIMEOUT_MS_MIN,
            CAPTURE_TIMEOUT_MS_MAX,
        );
        config.idle_timeout_ms = u64_or(
            voice,
            "idleTimeoutMs",
            config.idle_timeout_ms,
            0,
            IDLE_TIMEOUT_MS_MAX,
        );
        if voice.get("device").is_some_and(Value::is_null) {
            config.device = None;
        } else if let Some(device) = voice.get("device").and_then(Value::as_str) {
            config.device = Some(device.to_string());
        }
        if let Some(keep) = voice.get("keepWav").and_then(Value::as_bool) {
            config.keep_wav = keep;
        }
        if let Some(dir) = voice.get("wavDir").and_then(Value::as_str) {
            config.wav_dir = Some(expand_tilde_in(Path::new(dir), &home));
        }
        config
    }

    /// Strict variant of [`from_value`](Self::from_value): a `voice` key with
    /// the wrong type or an out-of-range number is an error naming the key.
    pub fn try_from_value(value: Option<&Value>) -> anyhow::Result<Self> {
        let mut config = Self::default();
        let Some(value) = value else {
            return Ok(config);
        };
        let Some(voice) = value.get("voice") else {
            return Ok(config);
        };
        if voice.is_null() {
            return Ok(config);
        }
        let voice = voice
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("voice: expected an object"))?;
        let home = os_home();
        if let Some(entry) = voice.get("python") {
            config.python =
                expand_tilde_in(Path::new(string_field("voice.python", entry)?), &home);
        }
        if let Some(entry) = voice.get("sourceDir") {
            config.source_dir = Some(expand_tilde_in(
                Path::new(string_field("voice.sourceDir", entry)?),
                &home,
            ));
        }
        if let Some(entry) = voice.get("backend") {
            let value = string_field("voice.backend", entry)?;
            config.backend = Backend::parse(value).ok_or_else(|| {
                anyhow::anyhow!(
                    "voice.backend: expected \"native\" or \"python\", got {value:?}"
                )
            })?;
        } else if voice.get("python").is_some() || voice.get("sourceDir").is_some() {
            // Explicit legacy inputs keep the external worker working.
            config.backend = Backend::Python;
        }
        if let Some(entry) = voice.get("language") {
            let language = string_field("voice.language", entry)?;
            if !LANGUAGES.contains(&language) {
                anyhow::bail!(
                    "voice.language: expected one of {}, got {language:?}",
                    LANGUAGES.join(", ")
                );
            }
            config.language = language.to_string();
        }
        if let Some(entry) = voice.get("threads") {
            config.threads = u32::try_from(u64_field("voice.threads", entry)?)
                .map_err(|_| anyhow::anyhow!("voice.threads: expected a 32-bit integer"))?;
        }
        if let Some(entry) = voice.get("model") {
            config.model = string_field("voice.model", entry)?.to_string();
        }
        if let Some(entry) = voice.get("modelDir") {
            config.model_dir = Some(expand_tilde_in(
                Path::new(string_field("voice.modelDir", entry)?),
                &home,
            ));
        }
        if let Some(entry) = voice.get("enabled") {
            config.enabled = bool_field("voice.enabled", entry)?;
        }
        if let Some(entry) = voice.get("autoSend") {
            config.auto_send = bool_field("voice.autoSend", entry)?;
        }
        if let Some(entry) = voice.get("thresholdDb") {
            config.threshold_db = number_field("voice.thresholdDb", entry)?;
        }
        if let Some(entry) = voice.get("silenceMs") {
            config.silence_ms = u64_field("voice.silenceMs", entry)?;
        }
        if let Some(entry) = voice.get("noSpeechMs") {
            config.no_speech_ms = u64_field("voice.noSpeechMs", entry)?;
        }
        if let Some(entry) = voice.get("maxMs") {
            config.max_ms = u64_field("voice.maxMs", entry)?;
        }
        if let Some(entry) = voice.get("startupTimeoutMs") {
            config.startup_timeout_ms = u64_field("voice.startupTimeoutMs", entry)?;
        }
        if let Some(entry) = voice.get("transcriptionTimeoutMs") {
            config.transcription_timeout_ms =
                u64_field("voice.transcriptionTimeoutMs", entry)?;
        }
        if let Some(entry) = voice.get("captureTimeoutMs") {
            config.capture_timeout_ms = u64_field("voice.captureTimeoutMs", entry)?;
        }
        if let Some(entry) = voice.get("idleTimeoutMs") {
            config.idle_timeout_ms = u64_field("voice.idleTimeoutMs", entry)?;
        }
        if let Some(entry) = voice.get("device") {
            if entry.is_null() {
                config.device = None;
            } else {
                config.device = Some(string_field("voice.device", entry)?.to_string());
            }
        }
        if let Some(entry) = voice.get("keepWav") {
            config.keep_wav = bool_field("voice.keepWav", entry)?;
        }
        if let Some(entry) = voice.get("wavDir") {
            config.wav_dir = Some(expand_tilde_in(
                Path::new(string_field("voice.wavDir", entry)?),
                &home,
            ));
        }
        config.validate()?;
        Ok(config)
    }

    /// Check every bound documented above. Cheap; the UI calls it once per
    /// config load so an invalid value is reported instead of half-applied.
    pub fn validate(&self) -> anyhow::Result<()> {
        finite_range(
            "voice.thresholdDb",
            self.threshold_db,
            THRESHOLD_DB_MIN,
            THRESHOLD_DB_MAX,
        )?;
        u64_range("voice.silenceMs", self.silence_ms, 0, SILENCE_MS_MAX)?;
        u64_range(
            "voice.noSpeechMs",
            self.no_speech_ms,
            NO_SPEECH_MS_MIN,
            NO_SPEECH_MS_MAX,
        )?;
        u64_range("voice.maxMs", self.max_ms, MAX_MS_MIN, MAX_MS_MAX)?;
        u64_range(
            "voice.startupTimeoutMs",
            self.startup_timeout_ms,
            STARTUP_TIMEOUT_MS_MIN,
            STARTUP_TIMEOUT_MS_MAX,
        )?;
        u64_range(
            "voice.transcriptionTimeoutMs",
            self.transcription_timeout_ms,
            TRANSCRIPTION_TIMEOUT_MS_MIN,
            TRANSCRIPTION_TIMEOUT_MS_MAX,
        )?;
        u64_range(
            "voice.captureTimeoutMs",
            self.capture_timeout_ms,
            CAPTURE_TIMEOUT_MS_MIN,
            CAPTURE_TIMEOUT_MS_MAX,
        )?;
        u64_range(
            "voice.idleTimeoutMs",
            self.idle_timeout_ms,
            0,
            IDLE_TIMEOUT_MS_MAX,
        )?;
        if !LANGUAGES.contains(&self.language.as_str()) {
            anyhow::bail!(
                "voice.language: expected one of {}, got {:?}",
                LANGUAGES.join(", "),
                self.language
            );
        }
        if !(THREADS_MIN..=THREADS_MAX).contains(&self.threads) {
            anyhow::bail!(
                "voice.threads: {} is outside {THREADS_MIN}..={THREADS_MAX}",
                self.threads
            );
        }
        if self.model.trim().is_empty() {
            anyhow::bail!("voice.model: must not be empty");
        }
        if self.python.as_os_str().is_empty() {
            anyhow::bail!("voice.python: must not be empty");
        }
        Ok(())
    }

    /// rally's own directory for voice scratch files: `<cache>/voice`.
    pub(crate) fn voice_dir(&self) -> PathBuf {
        Global::resolve().cache.join("voice")
    }
}

fn within(value: f64, min: f64, max: f64) -> bool {
    value.is_finite() && (min..=max).contains(&value)
}

fn u64_or(voice: &Value, key: &str, current: u64, min: u64, max: u64) -> u64 {
    match voice.get(key).and_then(Value::as_u64) {
        Some(value) if (min..=max).contains(&value) => value,
        _ => current,
    }
}

fn u64_range(key: &str, value: u64, min: u64, max: u64) -> anyhow::Result<()> {
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        anyhow::bail!("{key}: {value} is outside {min}..={max}")
    }
}

fn finite_range(key: &str, value: f64, min: f64, max: f64) -> anyhow::Result<()> {
    if within(value, min, max) {
        Ok(())
    } else {
        anyhow::bail!("{key}: {value} is outside {min}..={max}")
    }
}

fn string_field<'a>(key: &str, value: &'a Value) -> anyhow::Result<&'a str> {
    value
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("{key}: expected a string"))
}

fn bool_field(key: &str, value: &Value) -> anyhow::Result<bool> {
    value
        .as_bool()
        .ok_or_else(|| anyhow::anyhow!("{key}: expected true or false"))
}

fn u64_field(key: &str, value: &Value) -> anyhow::Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| anyhow::anyhow!("{key}: expected a non-negative integer"))
}

fn number_field(key: &str, value: &Value) -> anyhow::Result<f64> {
    value
        .as_f64()
        .ok_or_else(|| anyhow::anyhow!("{key}: expected a number"))
}

fn env_path(key: &str, home: &Path) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .map(|path| expand_tilde_in(&path, home))
}

/// Expand a leading `~` or `~/...` to `home`; every other path is unchanged.
///
/// Pure so the tests can pass a fake home instead of mutating the environment.
fn expand_tilde_in(path: &Path, home: &Path) -> PathBuf {
    if path == Path::new("~") {
        return home.to_path_buf();
    }
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.to_path_buf(),
    }
}

fn env_string(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use serde_json::json;

    use rally_util::global::os_home;

    use super::{
        Backend, Config, DEFAULT_MODEL, IDLE_TIMEOUT_MS_MAX, LANGUAGES, MAX_MS_MAX, THREADS_MAX,
        default_threads, expand_tilde_in,
    };

    #[test]
    fn defaults_are_multilingual_review_first_and_optional() {
        let config = Config::plain();
        assert_eq!(config.backend, Backend::Native);
        assert_eq!(config.language, "auto");
        assert_eq!(config.threads, default_threads());
        assert!((1..=THREADS_MAX).contains(&config.threads));
        assert_eq!(config.model, DEFAULT_MODEL);
        assert_eq!(config.model, "base");
        assert!(config.enabled, "dictation is on by default, no enable flag");
        assert!(!config.auto_send);
        assert_eq!(config.python, PathBuf::from("python3"));
        assert_eq!(config.source_dir, None, "no checkout is discovered");
        assert_eq!(config.model_dir, None, "no model dir is discovered");
        assert_eq!(config.startup_timeout_ms, 30_000);
        assert_eq!(config.transcription_timeout_ms, 60_000);
        assert_eq!(config.capture_timeout_ms, 2_000);
        assert_eq!(config.idle_timeout_ms, 0, "idle shutdown is disabled");
    }

    #[test]
    fn from_value_reads_every_voice_key() {
        let value = json!({
            "voice": {
                "backend": "native",
                "language": "fr",
                "threads": 8,
                "python": "/opt/env/bin/python",
                "sourceDir": "/opt/voice/src",
                "model": "small.en",
                "modelDir": "/opt/voice/models",
                "autoSend": true,
                "thresholdDb": -35.5,
                "silenceMs": 500,
                "noSpeechMs": 2_000,
                "maxMs": 10_000,
                "device": "hw:1,0",
                "keepWav": true,
                "wavDir": "/var/tmp/wavs",
                "startupTimeoutMs": 5_000,
                "transcriptionTimeoutMs": 20_000,
                "captureTimeoutMs": 750,
                "idleTimeoutMs": 120_000
            }
        });
        let config = Config::from_value(Some(&value));
        assert_eq!(config.backend, Backend::Native, "explicit backend wins");
        assert_eq!(config.language, "fr");
        assert_eq!(config.threads, 8);
        assert_eq!(config.python, PathBuf::from("/opt/env/bin/python"));
        assert_eq!(config.source_dir, Some(PathBuf::from("/opt/voice/src")));
        assert_eq!(config.model, "small.en");
        assert_eq!(config.model_dir, Some(PathBuf::from("/opt/voice/models")));
        assert!(config.auto_send);
        assert_eq!(config.threshold_db, -35.5);
        assert_eq!(config.silence_ms, 500);
        assert_eq!(config.no_speech_ms, 2_000);
        assert_eq!(config.max_ms, 10_000);
        assert_eq!(config.device.as_deref(), Some("hw:1,0"));
        assert!(config.keep_wav);
        assert_eq!(config.wav_dir, Some(PathBuf::from("/var/tmp/wavs")));
        assert_eq!(config.startup_timeout_ms, 5_000);
        assert_eq!(config.transcription_timeout_ms, 20_000);
        assert_eq!(config.capture_timeout_ms, 750);
        assert_eq!(config.idle_timeout_ms, 120_000);
    }

    #[test]
    fn try_from_value_accepts_the_same_valid_config() {
        let value = json!({
            "voice": {
                "python": "/opt/env/bin/python",
                "model": "small",
                "autoSend": false,
                "thresholdDb": -30,
                "silenceMs": 0,
                "noSpeechMs": 3_000,
                "maxMs": 15_000,
                "captureTimeoutMs": 1_000,
                "startupTimeoutMs": 10_000,
                "transcriptionTimeoutMs": 30_000,
                "idleTimeoutMs": 0
            }
        });
        assert_eq!(
            Config::try_from_value(Some(&value)).unwrap(),
            Config::from_value(Some(&value))
        );
    }

    #[test]
    fn from_value_without_voice_keeps_defaults() {
        assert_eq!(Config::from_value(None), Config::default());
        assert_eq!(
            Config::from_value(Some(&json!({"other": 1}))),
            Config::default()
        );
        assert_eq!(Config::try_from_value(None).unwrap(), Config::default());
    }

    #[test]
    fn from_value_ignores_wrong_types() {
        let value = json!({"voice": {
            "model": 7,
            "backend": 7,
            "language": false,
            "threads": "many",
            "silenceMs": "soon",
            "device": false,
            "captureTimeoutMs": "later",
            "autoSend": 1
        }});
        let config = Config::from_value(Some(&value));
        let defaults = Config::default();
        assert_eq!(config.model, defaults.model);
        assert_eq!(config.backend, defaults.backend);
        assert_eq!(config.language, defaults.language);
        assert_eq!(config.threads, defaults.threads);
        assert_eq!(config.silence_ms, defaults.silence_ms);
        assert_eq!(config.device, defaults.device);
        assert_eq!(config.capture_timeout_ms, defaults.capture_timeout_ms);
        assert_eq!(config.auto_send, defaults.auto_send);
    }

    #[test]
    fn try_from_value_rejects_wrong_types_with_the_key_name() {
        for value in [
            json!({"voice": {"model": 7}}),
            json!({"voice": {"backend": 7}}),
            json!({"voice": {"language": false}}),
            json!({"voice": {"threads": "many"}}),
            json!({"voice": {"silenceMs": "soon"}}),
            json!({"voice": {"captureTimeoutMs": 1.5}}),
            json!({"voice": {"autoSend": 1}}),
            json!({"voice": {"device": false}}),
            json!({"voice": {"keepWav": "yes"}}),
            json!({"voice": "loud"}),
        ] {
            let error = Config::try_from_value(Some(&value)).unwrap_err().to_string();
            assert!(!error.is_empty(), "{value}");
        }
    }

    #[test]
    fn unknown_backend_and_language_are_rejected_strictly() {
        for value in [
            json!({"voice": {"backend": "whisper"}}),
            json!({"voice": {"language": "de"}}),
        ] {
            assert!(
                Config::try_from_value(Some(&value)).is_err(),
                "{value} must be rejected"
            );
            // The lenient reader keeps the default instead.
            assert_eq!(
                Config::from_value(Some(&value)),
                Config::default(),
                "{value}"
            );
        }
    }

    #[test]
    fn legacy_python_inputs_select_the_compatibility_backend() {
        for value in [
            json!({"voice": {"python": "/opt/env/bin/python"}}),
            json!({"voice": {"sourceDir": "/opt/voice/src"}}),
        ] {
            assert_eq!(
                Config::try_from_value(Some(&value)).unwrap().backend,
                Backend::Python,
                "{value}"
            );
            assert_eq!(
                Config::from_value(Some(&value)).backend,
                Backend::Python,
                "{value}"
            );
        }
        // An explicit backend wins over a legacy path.
        let value = json!({"voice": {"backend": "native", "python": "/opt/env/bin/python"}});
        assert_eq!(
            Config::try_from_value(Some(&value)).unwrap().backend,
            Backend::Native
        );
    }

    #[test]
    fn every_documented_language_is_accepted() {
        for language in LANGUAGES {
            let value = json!({"voice": {"language": language}});
            assert_eq!(
                Config::try_from_value(Some(&value)).unwrap().language,
                language
            );
        }
    }

    #[test]
    fn backend_names_round_trip() {
        for backend in [Backend::Native, Backend::Python] {
            assert_eq!(Backend::parse(backend.as_str()), Some(backend));
            assert_eq!(backend.to_string(), backend.as_str());
        }
        assert_eq!(Backend::parse(" Native "), Some(Backend::Native));
        assert_eq!(Backend::parse("whisper"), None);
    }

    #[test]
    fn out_of_range_numbers_are_rejected_by_try_and_ignored_by_from_value() {
        let defaults = Config::plain();
        let value = json!({"voice": {
            "maxMs": 0,
            "captureTimeoutMs": 999_999_999u64,
            "idleTimeoutMs": IDLE_TIMEOUT_MS_MAX + 1,
            "threads": 100,
            "thresholdDb": 10.0
        }});
        let lenient = Config::from_value(Some(&value));
        assert_eq!(lenient.max_ms, defaults.max_ms);
        assert_eq!(lenient.capture_timeout_ms, defaults.capture_timeout_ms);
        assert_eq!(lenient.idle_timeout_ms, defaults.idle_timeout_ms);
        assert_eq!(lenient.threads, defaults.threads);
        assert_eq!(lenient.threshold_db, defaults.threshold_db);
        assert!(Config::try_from_value(Some(&value)).is_err());
    }

    #[test]
    fn validate_rejects_every_bad_bound() {
        let mut config = Config::plain();
        assert!(config.validate().is_ok());

        config.threshold_db = f64::INFINITY;
        assert!(config.validate().is_err());
        config.threshold_db = f64::NAN;
        assert!(config.validate().is_err());
        config.threshold_db = -40.0;

        config.max_ms = 0;
        assert!(config.validate().is_err());
        config.max_ms = MAX_MS_MAX + 1;
        assert!(config.validate().is_err());
        config.max_ms = 30_000;

        config.capture_timeout_ms = 0;
        assert!(config.validate().is_err());
        config.capture_timeout_ms = 2_000;

        config.startup_timeout_ms = 0;
        assert!(config.validate().is_err());
        config.startup_timeout_ms = 30_000;

        config.transcription_timeout_ms = 0;
        assert!(config.validate().is_err());
        config.transcription_timeout_ms = 60_000;

        config.no_speech_ms = 0;
        assert!(config.validate().is_err());
        config.no_speech_ms = 6_000;

        config.idle_timeout_ms = IDLE_TIMEOUT_MS_MAX + 1;
        assert!(config.validate().is_err());
        config.idle_timeout_ms = 0;

        config.language = "de".to_string();
        assert!(config.validate().is_err());
        config.language = "auto".to_string();

        config.threads = 0;
        assert!(config.validate().is_err());
        config.threads = THREADS_MAX + 1;
        assert!(config.validate().is_err());
        config.threads = default_threads();

        config.model = "  ".to_string();
        assert!(config.validate().is_err());
    }

    #[test]
    fn zero_silence_is_accepted_as_manual_mode() {
        let value = json!({"voice": {"silenceMs": 0}});
        assert_eq!(
            Config::try_from_value(Some(&value)).unwrap().silence_ms,
            0
        );
    }

    #[test]
    fn null_device_clears_it() {
        let value = json!({"voice": {"device": null}});
        assert_eq!(Config::from_value(Some(&value)).device, None);
        assert_eq!(
            Config::try_from_value(Some(&value)).unwrap().device,
            None
        );
    }

    #[test]
    fn enabled_defaults_on_and_only_explicit_false_opts_out() {
        assert!(Config::plain().enabled);
        assert!(Config::from_value(None).enabled);
        let off = json!({"voice": {"enabled": false}});
        assert!(!Config::from_value(Some(&off)).enabled);
        assert!(!Config::try_from_value(Some(&off)).unwrap().enabled);
        // A mistyped value never silently disables dictation.
        let bad = json!({"voice": {"enabled": "no"}});
        assert!(Config::from_value(Some(&bad)).enabled);
        assert!(Config::try_from_value(Some(&bad)).is_err());
    }

    #[test]
    fn auto_send_defaults_to_false() {
        assert!(!Config::plain().auto_send);
    }

    #[test]
    fn auto_send_can_be_enabled() {
        let value = json!({"voice": {"autoSend": true}});
        assert!(Config::from_value(Some(&value)).auto_send);
        assert!(Config::try_from_value(Some(&value)).unwrap().auto_send);
    }

    #[test]
    fn tilde_expands_to_home() {
        let home = Path::new("/home/tester");
        assert_eq!(
            expand_tilde_in(Path::new("~"), home),
            PathBuf::from("/home/tester")
        );
        assert_eq!(
            expand_tilde_in(Path::new("~/x"), home),
            PathBuf::from("/home/tester/x")
        );
        assert_eq!(
            expand_tilde_in(Path::new("~/x/y"), home),
            PathBuf::from("/home/tester/x/y")
        );
    }

    #[test]
    fn non_tilde_paths_are_unchanged() {
        let home = Path::new("/home/tester");
        assert_eq!(
            expand_tilde_in(Path::new("/abs/path"), home),
            PathBuf::from("/abs/path")
        );
        assert_eq!(
            expand_tilde_in(Path::new("relative/path"), home),
            PathBuf::from("relative/path")
        );
        assert_eq!(
            expand_tilde_in(Path::new("~user/x"), home),
            PathBuf::from("~user/x")
        );
    }

    #[test]
    fn from_value_expands_tilde_paths() {
        let home = os_home();
        let value = json!({
            "voice": {
                "python": "~/bin/python",
                "sourceDir": "~/src",
                "modelDir": "~",
                "wavDir": "~/wavs"
            }
        });
        let config = Config::from_value(Some(&value));
        assert_eq!(config.python, home.join("bin/python"));
        assert_eq!(config.source_dir, Some(home.join("src")));
        assert_eq!(config.model_dir, Some(home.clone()));
        assert_eq!(config.wav_dir, Some(home.join("wavs")));
    }
}
