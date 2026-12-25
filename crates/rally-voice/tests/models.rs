//! Public-contract checks for the Rally-owned STT model catalog.
//!
//! These tests stay off the network and never write to Rally's real data
//! directory: they only read paths and exercise the read-only helpers.

use rally_util::global::Global;
use rally_voice::models::{
    CandidateSpec, DownloadProgress, ModelSpec, candidates, catalog, is_installed, model,
    model_path, remove, verify, verify_path,
};

/// The pinned upstream revision every catalog URL resolves at.
const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

#[test]
fn catalog_pins_the_multilingual_models() {
    let models = catalog();
    assert!(std::ptr::eq(models, catalog()));
    assert_eq!(models.len(), 6);
    let ids: Vec<_> = models.iter().map(|spec| spec.id).collect();
    assert_eq!(
        ids,
        vec!["tiny", "base", "small-q5", "small", "medium-q5", "turbo-q5"]
    );
    // Ids, filenames and digests are unique: a chooser key or a file on
    // disk must never be ambiguous between two catalog entries.
    for values in [
        models.iter().map(|spec| spec.id).collect::<Vec<_>>(),
        models.iter().map(|spec| spec.filename).collect::<Vec<_>>(),
        models.iter().map(|spec| spec.sha256).collect::<Vec<_>>(),
    ] {
        let mut unique = values.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), values.len(), "{values:?}");
    }
    for spec in models {
        assert!(
            spec.filename.starts_with("ggml-") && spec.filename.ends_with(".bin"),
            "{}",
            spec.filename
        );
        assert!(!spec.filename.contains(['/', '\\']));
        // Chooser metadata is present on every installable model.
        assert_eq!(spec.engine, "whisper.cpp", "{}", spec.id);
        assert_eq!(spec.languages, &["en", "fr", "ar"], "{}", spec.id);
        assert_eq!(spec.licence, "MIT", "{}", spec.id);
        assert!(!spec.speed_label.is_empty(), "{}", spec.id);
        assert!(!spec.quality_label.is_empty(), "{}", spec.id);
        assert!(spec.darija_note.contains("Arabic (ar)"), "{}", spec.id);
        assert!(spec.darija_note.contains("unvalidated"), "{}", spec.id);
        assert_eq!(spec.sha256.len(), 64);
        assert!(
            spec.sha256
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{}",
            spec.sha256
        );
        let prefix = format!(
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}/"
        );
        assert!(spec.url.starts_with(prefix.as_str()));
        assert!(spec.url.ends_with(spec.filename));
        assert!(spec.bytes > 0);
        assert!(spec.estimated_ram_mb > 0);
    }

    let tiny = model("tiny").unwrap();
    assert_eq!(tiny.filename, "ggml-tiny.bin");
    assert_eq!(tiny.bytes, 77_691_713);
    assert_eq!(tiny.estimated_ram_mb, 273);
    assert_eq!(
        tiny.sha256,
        "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21"
    );

    let base = model("base").unwrap();
    assert_eq!(base.filename, "ggml-base.bin");
    assert_eq!(base.bytes, 147_951_465);
    assert_eq!(base.estimated_ram_mb, 388);
    assert_eq!(
        base.sha256,
        "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe"
    );

    let small = model("small").unwrap();
    assert_eq!(small.filename, "ggml-small.bin");
    assert_eq!(small.bytes, 487_601_967);
    assert_eq!(small.estimated_ram_mb, 852);
    assert_eq!(
        small.sha256,
        "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b"
    );
    assert!(!small.recommended);

    let small_q5 = model("small-q5").unwrap();
    assert_eq!(small_q5.name, "Small Q5 (fast, multilingual)");
    assert_eq!(small_q5.filename, "ggml-small-q5_1.bin");
    assert_eq!(small_q5.bytes, 190_085_487);
    assert_eq!(small_q5.estimated_ram_mb, 550);
    assert_eq!(
        small_q5.sha256,
        "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb"
    );
    assert!(small_q5.recommended, "fast balanced pick is recommended");

    let medium_q5 = model("medium-q5").unwrap();
    assert_eq!(medium_q5.filename, "ggml-medium-q5_0.bin");
    assert_eq!(medium_q5.bytes, 539_212_467);
    assert_eq!(medium_q5.estimated_ram_mb, 1150);
    assert_eq!(
        medium_q5.sha256,
        "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f"
    );

    let turbo_q5 = model("turbo-q5").unwrap();
    assert_eq!(turbo_q5.name, "Large v3 Turbo Q5 (best quality)");
    assert_eq!(turbo_q5.filename, "ggml-large-v3-turbo-q5_0.bin");
    assert_eq!(turbo_q5.bytes, 574_041_195);
    assert_eq!(turbo_q5.estimated_ram_mb, 1250);
    assert_eq!(
        turbo_q5.sha256,
        "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"
    );
    assert!(turbo_q5.recommended, "Arabic/French quality pick is recommended");
    assert!(base.recommended, "the small default is recommended");
    assert!(!tiny.recommended);
}

#[test]
fn candidates_are_benchmark_track_only_never_installable() {
    let list = candidates();
    assert!(std::ptr::eq(list, candidates()));
    let ids: Vec<_> = list.iter().map(|spec| spec.id).collect();
    assert_eq!(
        ids,
        vec![
            "parakeet-tdt-0.6b-v3",
            "nemotron-3.5-streaming",
            "qwen3-asr-0.6b",
            "wav2vec2-darija",
            "kokoro-82m",
            "piper-ar-jo",
        ]
    );
    let installable: Vec<_> = catalog().iter().map(|spec| spec.id).collect();
    for spec in list {
        // No candidate leaks into the installable catalog or its paths:
        // there is no download, select or verify route for one.
        assert!(!installable.contains(&spec.id), "{}", spec.id);
        assert!(model(spec.id).is_err(), "{}", spec.id);
        assert!(model_path(spec.id).is_err(), "{}", spec.id);
        assert!(!is_installed(spec.id), "{}", spec.id);
        assert!(matches!(spec.kind, "stt" | "tts"), "{}", spec.id);
        assert!(!spec.name.is_empty() && !spec.engine.is_empty(), "{}", spec.id);
        assert!(!spec.languages.is_empty(), "{}", spec.id);
        assert!(!spec.licence.is_empty(), "{}", spec.id);
        assert!(!spec.status_note.is_empty(), "{}", spec.id);
        assert!(!spec.size_label.is_empty(), "{}", spec.id);
        // Honest status: every candidate says it is not installable, and
        // none claims proven Darija support.
        assert!(
            spec.status_note.contains("not installable"),
            "{}: {}",
            spec.id,
            spec.status_note
        );
    }
    let by_id = |id: &str| list.iter().find(|spec| spec.id == id).unwrap();
    assert_eq!(by_id("parakeet-tdt-0.6b-v3").languages, &["en", "fr"]);
    assert_eq!(by_id("parakeet-tdt-0.6b-v3").licence, "CC-BY-4.0");
    assert_eq!(by_id("nemotron-3.5-streaming").languages, &["en", "fr", "ar"]);
    assert_eq!(by_id("qwen3-asr-0.6b").licence, "Apache-2.0");
    assert_eq!(by_id("wav2vec2-darija").languages, &["ary"]);
    assert_eq!(by_id("kokoro-82m").kind, "tts");
    assert_eq!(by_id("piper-ar-jo").kind, "tts");
    assert!(by_id("piper-ar-jo").status_note.contains("not Darija"));
    // CandidateSpec is Copy/Serialize like ModelSpec, for chooser payloads.
    fn takes_candidate(spec: CandidateSpec) -> CandidateSpec {
        spec
    }
    let copied = *by_id("kokoro-82m");
    assert_eq!(takes_candidate(copied).id, "kokoro-82m");
    let value = serde_json::to_value(copied).unwrap();
    for key in [
        "id",
        "name",
        "kind",
        "engine",
        "languages",
        "licence",
        "status_note",
        "size_label",
    ] {
        assert!(value.as_object().unwrap().contains_key(key), "{key}");
    }
}

#[test]
fn model_spec_serializes_the_documented_fields() {
    let spec = *model("tiny").unwrap();
    let value = serde_json::to_value(spec).unwrap();
    let object = value.as_object().unwrap();
    for key in [
        "id",
        "name",
        "filename",
        "bytes",
        "estimated_ram_mb",
        "sha256",
        "url",
        "engine",
        "languages",
        "licence",
        "recommended",
        "speed_label",
        "quality_label",
        "darija_note",
    ] {
        assert!(object.contains_key(key), "{key}");
    }
    assert_eq!(object.len(), 14, "{object:?}");
    assert_eq!(object["engine"].as_str(), Some("whisper.cpp"));
    assert_eq!(object["languages"], serde_json::json!(["en", "fr", "ar"]));
    assert_eq!(object["recommended"].as_bool(), Some(false));
    assert_eq!(object["id"].as_str(), Some("tiny"));
    assert_eq!(object["bytes"].as_u64(), Some(77_691_713));
}

#[test]
fn model_specs_are_cheap_to_share() {
    fn takes_spec(spec: ModelSpec) -> ModelSpec {
        spec
    }

    let spec = *model("base").unwrap();
    let copied = spec; // Copy
    let cloned = spec.clone(); // Clone
    assert_eq!(copied.id, spec.id);
    assert_eq!(cloned.id, spec.id);
    assert_eq!(takes_spec(spec).id, "base");
}

#[test]
fn download_progress_has_the_documented_states() {
    let events = [
        DownloadProgress::Downloading {
            received: 1,
            total: 2,
        },
        DownloadProgress::Verifying,
        DownloadProgress::Installed,
        DownloadProgress::Cancelled,
    ];
    for event in events {
        let cloned = event.clone();
        assert!(!format!("{cloned:?}").is_empty());
    }
}

#[test]
fn unknown_models_are_actionable_everywhere() {
    for id in ["", "medium", "../ggml-base.bin", "base.en", "base/../base"] {
        assert!(model(id).is_err(), "{id}");
        assert!(model_path(id).is_err(), "{id}");
        assert!(verify(id).is_err(), "{id}");
        assert!(remove(id).is_err(), "{id}");
        assert!(!is_installed(id), "{id}");
        let error = verify(id).unwrap_err().to_string();
        assert!(error.contains("unknown voice model"), "{error}");
        assert!(error.contains("/voice"), "{error}");
    }
}

#[test]
fn model_path_is_rally_owned_storage_only() {
    let expected = Global::resolve().data.join("voice").join("models");
    for spec in catalog() {
        let path = model_path(spec.id).unwrap();
        assert_eq!(path.parent().unwrap(), expected.as_path());
        assert_eq!(path, expected.join(spec.filename));
        assert_eq!(path.file_name().unwrap().to_str().unwrap(), spec.filename);
    }
}

#[test]
fn read_only_helpers_never_create_the_models_directory() {
    let models = Global::resolve().data.join("voice").join("models");
    let existed = models.exists();
    let _ = model_path("tiny").unwrap();
    let _ = model("small").unwrap();
    assert!(!is_installed("not-a-model"));
    assert!(verify("not-a-model").is_err());
    assert_eq!(
        models.exists(),
        existed,
        "read-only helpers must not create Rally's models directory"
    );
}

#[test]
fn verify_path_is_read_only_and_pins_size_and_digest() {
    let dir = std::env::temp_dir().join(format!("rally-voice-models-it-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    let candidate = dir.join("candidate.bin");
    std::fs::write(&candidate, b"not the model").unwrap();
    let error = verify_path("base", &candidate).unwrap_err().to_string();
    assert!(error.contains("147951465"), "{error}");
    assert!(error.contains("/voice"), "{error}");
    assert!(verify_path("unknown-model", &candidate).is_err());
    assert_eq!(std::fs::read(&candidate).unwrap(), b"not the model".to_vec());

    let missing = dir.join("missing.bin");
    let error = verify_path("base", &missing).unwrap_err().to_string();
    assert!(error.contains("not installed"), "{error}");
    assert!(error.contains("/voice"), "{error}");
    assert!(!missing.exists());

    let _ = std::fs::remove_dir_all(&dir);
}
