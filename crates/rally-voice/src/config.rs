//! Voice dictation settings: environment defaults, overridden by `voice.*` in the rally config.

use std::path::{Path, PathBuf};

use serde_json::Value;

use rally_util::global::{Global, os_home};

/// Everything the capture, VAD and STT stages need.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Python interpreter that hosts the STT worker.
    pub python: PathBuf,
    /// Directory holding the `voice_agent` package (`PYTHONPATH`).
    pub source_dir: Option<PathBuf>,
    /// Whisper model name passed to the worker.
    pub model: String,
    /// Optional directory holding the model weights.
    pub model_dir: Option<PathBuf>,
    /// Hand the transcript to the editor without the user pressing a key.
    pub auto_send: bool,
    /// dBFS at or above which a chunk counts as speech.
    pub threshold_db: f64,
    /// Trailing silence (ms) that ends an utterance that already had speech.
    pub silence_ms: u64,
    /// How long (ms) to wait for any speech before giving up.
    pub no_speech_ms: u64,
    /// Hard cap (ms) on one utterance.
    pub max_ms: u64,
    /// ALSA device passed to `arecord -D`.
    pub device: Option<String>,
    /// Keep the recorded WAV after transcription (debugging).
    pub keep_wav: bool,
    /// Where WAV files go; defaults to `<cache>/voice`.
    pub wav_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        let home = os_home();
        let python = env_path("RALLY_VOICE_PYTHON", &home).unwrap_or_else(|| {
            let venv = home.join("Work/voice-agent/.venv/bin/python");
            if venv.exists() {
                venv
            } else {
                PathBuf::from("python3")
            }
        });
        let source_dir = env_path("RALLY_VOICE_SOURCE", &home).or_else(|| {
            let dir = home.join("Work/voice-agent/src");
            dir.exists().then_some(dir)
        });
        let model_dir = env_path("RALLY_VOICE_MODEL_DIR", &home).or_else(|| {
            let dir = home.join("Work/voice-agent/models/whisper");
            dir.exists().then_some(dir)
        });
        let model = env_string("RALLY_VOICE_MODEL").unwrap_or_else(|| "base.en".to_string());
        Self {
            python,
            source_dir,
            model,
            model_dir,
            auto_send: true,
            threshold_db: -40.0,
            silence_ms: 900,
            no_speech_ms: 6_000,
            max_ms: 30_000,
            device: None,
            keep_wav: false,
            wav_dir: None,
        }
    }
}

impl Config {
    /// Start from [`Default`] and apply the `voice.*` keys of `value`.
    ///
    /// `value` is the whole rally config object; only `voice` is read. Missing or
    /// mistyped keys leave the default in place.
    pub fn from_value(value: Option<&Value>) -> Self {
        let mut config = Self::default();
        let Some(voice) = value.and_then(|value| value.get("voice")) else {
            return config;
        };
        let home = os_home();
        if let Some(python) = voice.get("python").and_then(Value::as_str) {
            config.python = expand_tilde_in(Path::new(python), &home);
        }
        if let Some(dir) = voice.get("sourceDir").and_then(Value::as_str) {
            config.source_dir = Some(expand_tilde_in(Path::new(dir), &home));
        }
        if let Some(model) = voice.get("model").and_then(Value::as_str) {
            config.model = model.to_string();
        }
        if let Some(dir) = voice.get("modelDir").and_then(Value::as_str) {
            config.model_dir = Some(expand_tilde_in(Path::new(dir), &home));
        }
        if let Some(auto_send) = voice.get("autoSend").and_then(Value::as_bool) {
            config.auto_send = auto_send;
        }
        if let Some(threshold) = voice.get("thresholdDb").and_then(Value::as_f64) {
            config.threshold_db = threshold;
        }
        if let Some(silence) = voice.get("silenceMs").and_then(Value::as_u64) {
            config.silence_ms = silence;
        }
        if let Some(no_speech) = voice.get("noSpeechMs").and_then(Value::as_u64) {
            config.no_speech_ms = no_speech;
        }
        if let Some(max) = voice.get("maxMs").and_then(Value::as_u64) {
            config.max_ms = max;
        }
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

    /// rally's own directory for voice scratch files: `<cache>/voice`.
    pub(crate) fn voice_dir(&self) -> PathBuf {
        Global::resolve().cache.join("voice")
    }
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

    use super::{Config, expand_tilde_in};

    #[test]
    fn from_value_reads_every_voice_key() {
        let value = json!({
            "voice": {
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
                "wavDir": "/var/tmp/wavs"
            }
        });
        let config = Config::from_value(Some(&value));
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
    }

    #[test]
    fn from_value_without_voice_keeps_defaults() {
        assert_eq!(Config::from_value(None), Config::default());
        assert_eq!(
            Config::from_value(Some(&json!({"other": 1}))),
            Config::default()
        );
    }

    #[test]
    fn from_value_ignores_wrong_types() {
        let value = json!({"voice": {"model": 7, "silenceMs": "soon", "device": false}});
        let config = Config::from_value(Some(&value));
        let defaults = Config::default();
        assert_eq!(config.model, defaults.model);
        assert_eq!(config.silence_ms, defaults.silence_ms);
        assert_eq!(config.device, defaults.device);
    }

    #[test]
    fn null_device_clears_it() {
        let value = json!({"voice": {"device": null}});
        assert_eq!(Config::from_value(Some(&value)).device, None);
    }

    #[test]
    fn auto_send_defaults_to_true() {
        assert!(Config::default().auto_send);
    }

    #[test]
    fn auto_send_can_be_disabled() {
        let value = json!({"voice": {"autoSend": false}});
        assert!(!Config::from_value(Some(&value)).auto_send);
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
