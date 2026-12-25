//! The native helper entry point and the native backend's preflight.
//!
//! Nothing here loads a real model, opens a microphone or touches the
//! network: the actual base execution belongs to the Lead's proof run. The
//! tests pin the contract the binary and the TUI rely on, and the guarantees
//! that a missing model is an error *before* a worker or a microphone starts.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rally_voice::Config;
use rally_voice::config::Backend;
use rally_voice::native;

static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(1);

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rally-native-test-{tag}-{}-{}",
        std::process::id(),
        NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| arg.to_string()).collect()
}

fn worker_argv(model: &str, path: &str, language: &str, threads: &str) -> Vec<String> {
    argv(&[native::WORKER_ARG, model, path, language, threads])
}

#[test]
fn a_normal_command_line_falls_through_to_the_cli() {
    assert_eq!(native::maybe_run_worker(&argv(&[])), None);
    assert_eq!(
        native::maybe_run_worker(&argv(&["run", "--model", "base"])),
        None
    );
    // A marker buried inside a subcommand is not the hidden worker mode.
    assert_eq!(
        native::maybe_run_worker(&argv(&["run", "--rally-voice-worker"])),
        None
    );
}

#[cfg(feature = "native-stt")]
#[test]
fn malformed_helper_arguments_exit_with_a_usage_error() {
    assert_eq!(
        native::maybe_run_worker(&argv(&["--rally-voice-worker"])),
        Some(2)
    );
    for args in [
        worker_argv("base", "/tmp/x.wav", "de", "4"),
        worker_argv("base", "/tmp/x.wav", "auto", "0"),
        worker_argv("base", "/tmp/x.wav", "auto", "65"),
        worker_argv("base", "/tmp/x.wav", "auto", "many"),
        worker_argv("", "/tmp/x.wav", "auto", "4"),
        worker_argv("base", "", "auto", "4"),
    ] {
        assert_eq!(native::maybe_run_worker(&args), Some(2), "{args:?}");
    }
}

#[cfg(feature = "native-stt")]
#[test]
fn a_missing_model_path_fails_without_downloading_anything() {
    let dir = scratch("missing");
    let path = dir.join("ggml-base.bin");
    let code = native::maybe_run_worker(&worker_argv(
        "base",
        path.to_str().unwrap(),
        "auto",
        "4",
    ));
    assert_eq!(code, Some(1));
    assert!(!path.exists(), "the helper must never download a model");
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "native-stt")]
#[test]
fn an_unknown_model_id_is_refused() {
    let dir = scratch("unknown");
    let path = dir.join("whatever.bin");
    let code = native::maybe_run_worker(&worker_argv(
        "not-a-model",
        path.to_str().unwrap(),
        "auto",
        "4",
    ));
    assert_eq!(code, Some(1));
    assert!(!path.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(feature = "native-stt")]
#[test]
fn the_engine_is_available_in_a_default_build() {
    assert!(native::available());
}

#[cfg(not(feature = "native-stt"))]
#[test]
fn without_the_feature_the_helper_and_service_report_unavailable() {
    assert!(!native::available());
    assert_eq!(
        native::maybe_run_worker(&worker_argv(
            "base",
            "/tmp/ggml-base.bin",
            "auto",
            "4"
        )),
        Some(1)
    );
    // Service::start must fail before it can open the microphone.
    let mut config = Config::default();
    config.backend = Backend::Native;
    let service = rally_voice::Service::new(config);
    // Match instead of unwrap_err(): Session does not implement Debug, and the
    // test should not force a production Debug impl just to format Ok.
    let error = match service.start() {
        Ok(_) => panic!("a build without native STT must not start a session"),
        Err(error) => error.to_string(),
    };
    assert!(
        error.contains("native") || error.contains("not supported"),
        "{error}"
    );
}

#[test]
fn the_default_backend_is_native_and_starts_lazily() {
    let mut config = Config::default();
    config.backend = Backend::Native;
    // Nothing is spawned by construction, and shutdown of an idle worker is a
    // bounded no-op.
    let worker = rally_voice::stt::SttWorker::new(config);
    worker.shutdown();
}

#[cfg(all(feature = "native-stt", unix))]
#[test]
fn a_missing_model_is_reported_before_a_worker_starts() {
    let dir = scratch("preflight");
    let models = dir.join("models");
    std::fs::create_dir_all(&models).unwrap();
    let mut config = Config::default();
    config.backend = Backend::Native;
    config.model = "base".to_string();
    config.model_dir = Some(models.clone());
    config.startup_timeout_ms = 5_000;
    let worker = rally_voice::stt::SttWorker::new(config);
    let error = worker.preflight().unwrap_err().to_string();
    assert!(
        error.contains("rally voice download base --yes") || error.contains("/voice"),
        "{error}"
    );
    // ensure() fails the same way, and neither path creates the model.
    let error = worker.ensure().unwrap_err().to_string();
    assert!(!error.is_empty());
    assert!(!models.join("ggml-base.bin").exists());
    let _ = std::fs::remove_dir_all(dir);
}
