//! The independent voice CLI: model listing/status, install-state guards, the
//! transcribe error paths and the hidden native worker entry.
//!
//! No microphone, model file or network is used: every case stops before any
//! of those (nothing is installed in the isolated environment), so a real
//! download or a real inference would be a test bug, not a slow test.

mod common;

use common::Env;
use serde_json::Value;

fn run(env: &Env, args: &[&str]) -> (String, String, i32) {
    let out = env.run(args);
    (common::text(&out.stdout), common::text(&out.stderr), out.status.code().unwrap_or(-1))
}

/// `data/rally/voice/models` holds no files: read-only commands must not
/// install anything, and failed ones must not leave a partial download.
fn assert_no_models(env: &Env) {
    let models = env.path("data").join("rally").join("voice").join("models");
    if models.exists() {
        assert_eq!(std::fs::read_dir(&models).unwrap().count(), 0, "no model file may be written here");
    }
}

#[test]
fn the_voice_group_lists_every_subcommand() {
    let env = Env::new();
    let (stdout, _, code) = run(&env, &["voice", "--help"]);
    assert_eq!(code, 0);
    for name in ["list", "status", "download", "select", "remove", "transcribe", "bench"] {
        assert!(stdout.contains(name), "missing {name} in:\n{stdout}");
    }
    // The root help discovers the group too.
    let (root, _, _) = run(&env, &["--help"]);
    assert!(root.contains("voice"), "root help must list voice:\n{root}");
}

#[test]
fn the_static_completions_expose_the_voice_commands() {
    let env = Env::new();
    // The scripts are only printed and inspected as text: nothing is sourced
    // or evaluated, and no shell is installed.
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let (stdout, stderr, code) = run(&env, &["--completions", shell]);
        assert_eq!(code, 0, "{shell}: {stderr}");
        for word in ["voice", "transcribe", "tiny", "base", "small"] {
            assert!(stdout.contains(word), "{shell} completions miss {word}");
        }
        assert!(!stdout.contains("rally-voice-worker"), "{shell} must not expose the internal worker flag");
    }
}

#[test]
fn list_is_read_only_and_shows_the_catalog() {
    let env = Env::new();
    let (stdout, stderr, code) = run(&env, &["voice", "list"]);
    assert_eq!(code, 0, "{stderr}");
    for id in ["tiny", "base", "small-q5", "small", "medium-q5", "turbo-q5"] {
        assert!(stdout.contains(id), "missing {id} in:\n{stdout}");
    }
    assert!(stdout.contains("Selected: base"), "{stdout}");
    assert_no_models(&env);
    assert!(!env.path("config").join("rally").join("cli.json").exists(), "list must not write config");
}

#[test]
fn list_json_is_parseable_and_marks_the_selection() {
    let env = Env::new();
    let (stdout, stderr, code) = run(&env, &["voice", "list", "--json"]);
    assert_eq!(code, 0, "{stderr}");
    let value: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["selected"], "base");
    let models = value["models"].as_array().unwrap();
    assert_eq!(models.len(), 6);
    assert!(models.iter().any(|m| m["id"] == "base" && m["selected"] == true));
    assert!(models.iter().all(|m| m["installed"] == false), "nothing is installed in the test environment");
    assert!(models.iter().all(|m| m["estimatedRamMb"].is_u64() && m["bytes"].is_u64()));
}

#[test]
fn list_reads_the_selection_without_rewriting_the_config() {
    let env = Env::new();
    let config_dir = env.path("config").join("rally");
    std::fs::create_dir_all(&config_dir).unwrap();
    let file = config_dir.join("cli.json");
    let original = "{\n  // my voice setup\n  \"voice\": { \"model\": \"small\" },\n  \"theme\": { \"name\": \"nord\" }\n}\n";
    std::fs::write(&file, original).unwrap();
    let (stdout, stderr, code) = run(&env, &["voice", "list"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("Selected: small"), "{stdout}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original, "list must not rewrite the config");
}

#[test]
fn the_reported_selection_is_what_dictation_would_load() {
    let env = Env::new();
    // Environment set on the child only: parallel tests never see it.
    let status = |vars: &[(&str, &str)]| -> Value {
        let mut command = env.command(&["voice", "status", "--json"]);
        for (key, value) in vars {
            command.env(*key, *value);
        }
        let out = command.output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", common::text(&out.stderr));
        serde_json::from_str(&common::text(&out.stdout)).unwrap()
    };
    // The model the environment selects is the one dictation loads...
    assert_eq!(status(&[("RALLY_VOICE_MODEL", "tiny")])["selected"], "tiny");
    // ...and the explicit legacy Python inputs are reported as the python
    // backend instead of being claimed as native.
    assert_eq!(status(&[("RALLY_VOICE_PYTHON", "/opt/voice/python")])["backend"], "python");
}

#[test]
fn an_invalid_voice_config_warns_in_list_and_fails_status() {
    let env = Env::new();
    let config_dir = env.path("config").join("rally");
    std::fs::create_dir_all(&config_dir).unwrap();
    std::fs::write(config_dir.join("cli.json"), "{\n  // broken on purpose\n  \"voice\": { \"thresholdDb\": \"loud\" }\n}\n").unwrap();
    let (stdout, stderr, code) = run(&env, &["voice", "list"]);
    assert_eq!(code, 0, "the catalog is still useful");
    assert!(stderr.contains("warning"), "the invalid config is reported: {stderr}");
    assert!(stdout.contains("tiny") && stdout.contains("base") && stdout.contains("small"), "{stdout}");
    assert!(stdout.contains("Selected: none"), "no model is claimed when the config is invalid: {stdout}");
    let (_, stderr, code) = run(&env, &["voice", "status"]);
    assert_ne!(code, 0, "status is the diagnostic and must fail");
    assert!(stderr.contains("voice"), "the error names the setting: {stderr}");
}

#[test]
fn status_reports_the_selection_and_settings() {
    let env = Env::new();
    let (stdout, stderr, code) = run(&env, &["voice", "status"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("base"), "{stdout}");
    assert!(stdout.contains("native"), "{stdout}");
    let (json, _, code) = run(&env, &["voice", "status", "--json"]);
    assert_eq!(code, 0);
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["selected"], "base");
    assert_eq!(value["backend"], "native");
    assert!(value["nativeAvailable"].is_boolean(), "status reports whether native STT is compiled in");
    assert_eq!(value["language"], "auto");
    assert!(value["threads"].is_u64(), "the effective thread count is resolved, not left to the reader");
    assert_eq!(value["installed"].as_array().unwrap().len(), 0);
    assert_no_models(&env);
}

#[test]
fn unknown_and_traversing_model_ids_are_rejected_before_any_work() {
    let env = Env::new();
    // `download --yes` would go to the network for a valid id, so an invalid
    // one must fail in the catalog lookup first.
    for id in ["nope", ""] {
        let (_, stderr, code) = run(&env, &["voice", "download", id, "--yes"]);
        assert_ne!(code, 0, "{id:?} was accepted");
        assert!(stderr.to_lowercase().contains("model"), "{id:?}: {stderr}");
    }
    // Traversal ids go through select: read-only, so a broken check could
    // never delete or download anything.
    for id in ["../base", "base/../../x", ".."] {
        let (_, stderr, code) = run(&env, &["voice", "select", id]);
        assert_ne!(code, 0, "{id:?} was accepted");
        assert!(stderr.to_lowercase().contains("model"), "{id:?}: {stderr}");
    }
    assert_no_models(&env);
    assert!(!env.path("config").join("rally").join("cli.json").exists(), "a rejected id must not write config");
}

#[test]
fn download_without_yes_is_refused_in_a_non_tty() {
    let env = Env::new();
    // stdin is null in the test environment: never assume "yes".
    let (_, stderr, code) = run(&env, &["voice", "download", "base"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("--yes"), "{stderr}");
    assert_no_models(&env);
}

#[test]
fn remove_without_yes_is_refused_in_a_non_tty() {
    let env = Env::new();
    let (_, stderr, code) = run(&env, &["voice", "remove", "base"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("--yes"), "{stderr}");
    assert_no_models(&env);
}

#[test]
fn select_and_remove_refuse_an_uninstalled_model_and_keep_the_config() {
    let env = Env::new();
    let config_dir = env.path("config").join("rally");
    std::fs::create_dir_all(&config_dir).unwrap();
    let file = config_dir.join("cli.json");
    std::fs::write(&file, "{\n  // keep me\n  \"theme\": { \"name\": \"nord\" }\n}\n").unwrap();
    for args in [&["voice", "select", "base"][..], &["voice", "remove", "base", "--yes"][..]] {
        let (_, stderr, code) = run(&env, args);
        assert_ne!(code, 0, "{args:?} accepted an uninstalled model");
        let lower = stderr.to_lowercase();
        assert!(
            lower.contains("install") || lower.contains("download") || lower.contains("missing"),
            "{args:?}: {stderr}"
        );
    }
    let after = std::fs::read_to_string(&file).unwrap();
    assert!(after.contains("// keep me") && after.contains("nord"), "unrelated config lost:\n{after}");
    assert!(!after.contains("voice"), "a failed command must not write voice settings:\n{after}");
    assert_no_models(&env);
}

#[test]
fn a_missing_model_argument_is_a_parse_error_with_help() {
    let env = Env::new();
    let (stdout, stderr, code) = run(&env, &["voice", "select"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("Missing required argument"), "{stderr}");
    assert!(stdout.contains("rally voice select"), "{stdout}");
}

#[test]
fn transcribe_validates_language_and_threads() {
    let env = Env::new();
    let (_, stderr, code) = run(&env, &["voice", "transcribe", "x.wav", "--language", "klingon"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("language"), "{stderr}");
    let (_, stderr, code) = run(&env, &["voice", "transcribe", "x.wav", "--threads", "0"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("threads"), "{stderr}");
    let (_, stderr, code) = run(&env, &["voice", "transcribe", "x.wav", "--threads", "65"]);
    assert_eq!(code, 1);
    assert!(stderr.contains("threads"), "{stderr}");
}

#[test]
fn transcribe_rejects_a_missing_file() {
    let env = Env::new();
    let (_, stderr, code) = run(&env, &["voice", "transcribe", "missing.wav"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("missing.wav"), "{stderr}");
}

#[test]
fn transcribe_without_an_installed_model_fails_fast() {
    let env = Env::new();
    std::fs::write(env.path("work").join("audio.wav"), b"not really a wav").unwrap();
    let started = std::time::Instant::now();
    let (_, stderr, code) = run(&env, &["voice", "transcribe", "audio.wav"]);
    assert_ne!(code, 0);
    let lower = stderr.to_lowercase();
    assert!(lower.contains("model") || lower.contains("install"), "{stderr}");
    // The missing model is reported before any worker starts, so this must
    // never wait out a startup timeout.
    assert!(started.elapsed() < std::time::Duration::from_secs(15), "took {:?}", started.elapsed());
}

#[test]
fn the_hidden_worker_entry_fails_before_any_initialization() {
    let env = Env::new();
    let (stdout, stderr, code) = run(&env, &["--rally-voice-worker"]);
    assert_ne!(code, 0, "invalid worker arguments must fail");
    let combined = format!("{stdout}{stderr}");
    assert!(combined.contains("rally-voice-worker"), "no usage message:\n{combined}");
    assert!(
        !env.path("data").join("rally").exists(),
        "the worker entry must run before rally's directories, config, logging or provider store"
    );
}

#[test]
fn the_hidden_worker_entry_reports_a_missing_model_before_initializing() {
    let env = Env::new();
    let (stdout, stderr, code) = run(&env, &["--rally-voice-worker", "base", "/nonexistent/ggml-base.bin", "auto", "4"]);
    assert_ne!(code, 0);
    assert!(!format!("{stdout}{stderr}").trim().is_empty(), "the failure must be explained");
    // The helper may resolve the model's own storage path, but it must not
    // initialize rally: no logging, no database/provider store.
    let data = env.path("data").join("rally");
    assert!(!data.join("log").exists(), "the worker entry must not initialize logging or rally's directories");
    assert!(!data.join("rally.db").exists(), "the worker entry must not open the session/provider store");
}
