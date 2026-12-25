//! `rally voice ...`: the independent voice CLI.
//!
//! Every command here works without an LLM provider, a running server or the
//! model catalog: voice models are local files in rally's own data directory
//! and transcription runs the same warm STT worker dictation uses.
//!
//! Blocking work (hashing a model, a download, inference) always runs on a
//! worker thread. `voice download` and `voice transcribe` own their stop
//! handling: on a stop signal they set the worker's cancel flag and wait a
//! bounded time for its cleanup (a partial download removed, the STT helper
//! shut down), then exit with the signal's code. Every other blocking task
//! carries a guard that sets the same flag if its future is dropped.

use std::io::BufRead;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context;
use serde_json::{Value, json};

use crate::cli::parse::Input;
use crate::term::{EOL, write_stderr, write_stdout};
use rally_voice::models::{self, DownloadProgress};

/// Sets the cancel flag when the future that owns it is dropped.
///
/// `spawn_blocking` work cannot be aborted: dropping the join handle only
/// detaches it. The flag is how a Ctrl-C (which drops the awaiting future)
/// still asks the worker to stop, so a download removes its partial file and
/// a transcription shuts its helper down within their own bounds.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// A cancel flag plus the guard that sets it when the current task is dropped.
fn cancel_pair() -> (Arc<AtomicBool>, CancelOnDrop) {
    let flag = Arc::new(AtomicBool::new(false));
    (Arc::clone(&flag), CancelOnDrop(flag))
}

/// How long a stopped voice command waits for its worker to clean up.
///
/// A download notices the flag between socket reads (one stalled read is
/// bounded by its own 30 s timeout) and the warm STT worker kills and reaps
/// its helper within a couple of seconds. Five seconds keeps Ctrl-C
/// responsive; when that is not enough the worker is left to the process exit,
/// and a download can then leave an owned `.<model>.part` file. The next
/// download removes that stale part under the model lock, so it is recovery,
/// not a guaranteed clean claim.
const CLEANUP_BUDGET: Duration = Duration::from_secs(5);

/// What waiting for one blocking voice worker ended as.
enum Finished<T> {
    /// The worker ended on its own (success or failure).
    Done(Result<T, tokio::task::JoinError>),
    /// A stop signal arrived and the worker was asked to cancel.
    Stopped {
        /// The signal's process exit code (130 for SIGINT, 143 for SIGTERM).
        code: i32,
        /// Whether the worker finished its cleanup inside the budget.
        cleaned: bool,
    },
}

/// Wait for a blocking voice worker, letting a stop signal cancel it.
///
/// On a stop signal the cancel flag is set first (the worker stops at its next
/// bounded check), then the wait is bounded: a stuck read can delay the exit
/// but never hang it. The started request is never re-run.
async fn finish_on_stop<T>(handle: tokio::task::JoinHandle<T>, cancel: &Arc<AtomicBool>) -> Finished<T> {
    finish_on_stop_with(handle, cancel, crate::signals::stopped(), CLEANUP_BUDGET).await
}

/// [`finish_on_stop`] over an explicit stop source and budget, so the
/// cancellation and timeout paths are tested without sending a real signal.
async fn finish_on_stop_with<T, S>(
    mut handle: tokio::task::JoinHandle<T>,
    cancel: &Arc<AtomicBool>,
    stop: S,
    budget: Duration,
) -> Finished<T>
where
    S: std::future::Future<Output = &'static str>,
{
    tokio::select! {
        result = &mut handle => Finished::Done(result),
        name = stop => {
            cancel.store(true, Ordering::SeqCst);
            let cleaned = tokio::time::timeout(budget, &mut handle).await.is_ok();
            Finished::Stopped { code: crate::signals::exit_code(name), cleaned }
        }
    }
}

/// Persist the selected model as a managed native install, reporting a failed
/// write instead of claiming the selection was saved.
///
/// One atomic batch: `voice.model` set, the backend pinned to native, and any
/// custom `voice.modelDir` removed (the native backend honours a custom model
/// directory, so a leftover one would keep dictation on the old model). An
/// explicit legacy Python/source setting is kept: the explicit backend already
/// wins over it, and unrelated preferences are not ours to rewrite.
fn persist_selection(config: &mut rally_tui::config::Config, id: &str) -> anyhow::Result<()> {
    let changes: [(&str, Option<Value>); 3] = [
        ("voice.model", Some(json!(id))),
        ("voice.backend", Some(json!("native"))),
        ("voice.modelDir", None),
    ];
    config
        .try_set_many(&changes)
        .with_context(|| format!("saving voice settings to {}", config.path.display()))
}

/// Ask before a destructive or network action.
///
/// `--yes` answers for a script. Without it a non-interactive terminal is
/// refused (never assumed to be yes), and an interactive one gets a real
/// question. `Ok(false)` means the user declined.
///
/// The prompt and the line read run on a blocking thread: reading stdin blocks
/// until the user answers, and on the async thread that would stop a stop
/// signal from ever being polled (the command could not even be dropped).
async fn confirm(question: &str, yes: bool) -> anyhow::Result<bool> {
    if yes {
        return Ok(true);
    }
    if !crate::term::stdin_is_tty() {
        anyhow::bail!("refusing without confirmation: pass --yes in a non-interactive terminal");
    }
    let prompt = question.to_string();
    let answer = tokio::task::spawn_blocking(move || {
        write_stderr(&format!("{prompt} [y/N] "));
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer)?;
        Ok::<String, std::io::Error>(answer)
    })
    .await
    .context("reading the confirmation")??;
    let answer = answer.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}

/// The effective voice configuration: `voice.*` from cli.json over
/// [`rally_voice::Config`]'s defaults, which include the `RALLY_VOICE_*`
/// environment overrides dictation itself sees. Validated, so a bad value is
/// an actionable error instead of a silently different model.
fn effective_config() -> anyhow::Result<rally_voice::Config> {
    let cli = rally_tui::config::Config::load();
    rally_voice::Config::try_from_value(Some(&cli.raw))
}

/// One installed flag per catalog entry.
///
/// `is_installed` may hash a large model file, so it runs on a blocking
/// thread, never the async one.
async fn installed_models() -> anyhow::Result<Vec<bool>> {
    tokio::task::spawn_blocking(|| models::catalog().iter().map(|spec| models::is_installed(spec.id)).collect::<Vec<bool>>())
        .await
        .context("checking installed voice models")
}

pub async fn list(input: &Input) -> anyhow::Result<i32> {
    // The marker is the model dictation would really use (environment
    // overrides and validation included). An invalid voice config is a
    // warning here, not a reason to hide the catalog.
    let effective = effective_config();
    if let Err(error) = &effective {
        write_stderr(&format!("warning: {error:#}{EOL}"));
    }
    let selected = effective.ok().map(|config| config.model);
    let installed = installed_models().await?;
    let specs = models::catalog();
    if input.flag("json") {
        let rows: Vec<Value> = specs
            .iter()
            .zip(&installed)
            .map(|(spec, installed)| {
                json!({
                    "id": spec.id,
                    "name": spec.name,
                    "filename": spec.filename,
                    "bytes": spec.bytes,
                    "estimatedRamMb": spec.estimated_ram_mb,
                    "engine": spec.engine,
                    "languages": spec.languages,
                    "licence": spec.licence,
                    "recommended": spec.recommended,
                    "speedLabel": spec.speed_label,
                    "qualityLabel": spec.quality_label,
                    "darijaNote": spec.darija_note,
                    "installed": installed,
                    "selected": selected.as_deref() == Some(spec.id),
                })
            })
            .collect();
        let candidates: Vec<Value> = models::candidates()
            .iter()
            .map(|spec| {
                json!({
                    "id": spec.id,
                    "name": spec.name,
                    "kind": spec.kind,
                    "engine": spec.engine,
                    "languages": spec.languages,
                    "licence": spec.licence,
                    "statusNote": spec.status_note,
                    "sizeLabel": spec.size_label,
                    "installable": false,
                })
            })
            .collect();
        write_stdout(&format!(
            "{}{EOL}",
            super::pretty(&json!({ "selected": selected, "models": rows, "candidates": candidates }))
        ));
        return Ok(0);
    }
    let mut lines = vec!["VOICE MODELS".to_string()];
    for (spec, installed) in specs.iter().zip(&installed) {
        lines.push(format!(
            "{} {:<10} {:<28} {:>10}  ~{:>4} MB RAM  {:<11} {:<12} {:<9} {:<8} {}{}",
            if selected.as_deref() == Some(spec.id) { "*" } else { " " },
            spec.id,
            spec.filename,
            human_bytes(spec.bytes),
            spec.estimated_ram_mb,
            if *installed { "installed" } else { "available" },
            spec.engine,
            spec.languages.join("/"),
            spec.licence,
            spec.speed_label,
            if spec.recommended { "  [recommended]" } else { "" },
        ));
        lines.push(format!("             {} \u{2014} {}", spec.quality_label, spec.darija_note));
    }
    lines.push(String::new());
    lines.push("BENCHMARK TRACK (not installable yet)".to_string());
    for spec in models::candidates() {
        lines.push(format!(
            "  {:<24} {:<4} {:<38} {:<9} {}",
            spec.id,
            spec.kind,
            spec.engine,
            spec.languages.join("/"),
            spec.licence,
        ));
        lines.push(format!("             {} ({})", spec.status_note, spec.size_label));
    }
    lines.push(String::new());
    lines.push(match &selected {
        Some(model) => format!("Selected: {model}. Download a model with `rally voice download <model>`."),
        None => "Selected: none (fix the voice config above, then run `rally voice status`).".to_string(),
    });
    write_stdout(&format!("{}{EOL}", lines.join(EOL)));
    Ok(0)
}

pub async fn status(input: &Input) -> anyhow::Result<i32> {
    // The effective, validated config dictation would run with - cli.json,
    // rally_voice's defaults and the RALLY_VOICE_* environment - so this never
    // claims native/base while the real backend is python/small.
    let config = effective_config()?;
    let installed = installed_models().await?;
    let specs = models::catalog();
    let installed_ids: Vec<&str> =
        specs.iter().zip(&installed).filter(|(_, installed)| **installed).map(|(spec, _)| spec.id).collect();
    let available_ids: Vec<&str> =
        specs.iter().zip(&installed).filter(|(_, installed)| !**installed).map(|(spec, _)| spec.id).collect();
    let enabled = config.enabled;
    let selected = config.model.as_str();
    let backend = config.backend.as_str();
    let language = config.language.as_str();
    let threads = config.threads;
    let native = rally_voice::native::available();
    if input.flag("json") {
        write_stdout(&format!(
            "{}{EOL}",
            super::pretty(&json!({
                "enabled": enabled,
                "selected": selected,
                "backend": backend,
                "nativeAvailable": native,
                "language": language,
                "threads": threads,
                "installed": installed_ids,
                "available": available_ids,
            }))
        ));
        return Ok(0);
    }
    let mut lines = vec![
        "VOICE".to_string(),
        format!(
            "  dictation {}",
            if enabled { "on (default; voice.enabled: false turns it off)" } else { "off (voice.enabled: false)" }
        ),
        format!("  selected  {selected}"),
        format!("  backend   {backend}"),
        format!("  native    {}", if native { "available" } else { "unavailable in this build" }),
        format!("  language  {language}"),
        format!("  threads   {threads}"),
        format!(
            "  models    {}",
            if installed_ids.is_empty() {
                "none installed".to_string()
            } else {
                format!("{} installed: {}", installed_ids.len(), installed_ids.join(", "))
            }
        ),
    ];
    if installed_ids.is_empty() {
        lines.push(String::new());
        // No model yet: name the install route with its cost up front. The
        // download itself still asks for explicit consent (size + RAM)
        // unless `--yes` is passed; nothing is fetched automatically.
        match specs.iter().find(|spec| spec.id == selected) {
            Some(spec) => lines.push(format!(
                "No voice model installed. Install one from Settings (/voice in the TUI) or run `rally voice download {}` ({} download, ~{} MB RAM when loaded).",
                spec.id,
                human_bytes(spec.bytes),
                spec.estimated_ram_mb
            )),
            None => lines.push(
                "No voice model installed. Install one from Settings (/voice in the TUI) or run `rally voice download base`.".to_string(),
            ),
        }
    }
    write_stdout(&format!("{}{EOL}", lines.join(EOL)));
    Ok(0)
}

pub async fn download(input: &Input) -> anyhow::Result<i32> {
    let id = input.str("model").unwrap_or_default();
    let spec = models::model(&id)?;
    let question =
        format!("Download voice model {} ({}, ~{} MB RAM)?", spec.name, human_bytes(spec.bytes), spec.estimated_ram_mb);
    // `voice download` is a graceful command (main leaves stop handling to it),
    // so the question is raced against a stop signal: Ctrl-C exits without
    // ever starting the download.
    let confirmed = tokio::select! {
        result = confirm(&question, input.flag("yes")) => result?,
        name = crate::signals::stopped() => return Ok(crate::signals::exit_code(name)),
    };
    if !confirmed {
        write_stdout(&format!("Cancelled.{EOL}"));
        return Ok(0);
    }
    let (cancel, guard) = cancel_pair();
    let mut printer = ProgressPrinter::new();
    let download_id = id.clone();
    let worker_cancel = Arc::clone(&cancel);
    let handle = tokio::task::spawn_blocking(move || {
        models::download(&download_id, worker_cancel.as_ref(), |progress| printer.print(&progress))
    });
    match finish_on_stop(handle, &cancel).await {
        Finished::Done(result) => {
            drop(guard);
            let _installed = result.context("voice download task failed")??;
            write_stdout(&format!("Voice model {id} installed.{EOL}"));
            Ok(0)
        }
        Finished::Stopped { code, cleaned } => {
            if !cleaned {
                write_stderr(&format!(
                    "voice download: cleanup did not finish in {}s; a partial file may remain and the next download cleans it up.{EOL}",
                    CLEANUP_BUDGET.as_secs()
                ));
            }
            Ok(code)
        }
    }
}

pub async fn select(input: &Input) -> anyhow::Result<i32> {
    let id = input.str("model").unwrap_or_default();
    models::model(&id)?;
    // Confirming an install hashes the file: keep it off the async thread.
    let verify_id = id.clone();
    let hint = id.clone();
    let verified = tokio::task::spawn_blocking(move || models::verify(&verify_id))
        .await
        .context("verifying the voice model")?;
    let _path = verified
        .with_context(|| format!("voice model {hint} is not installed or is corrupt; run `rally voice download {hint}`"))?;
    let mut config = rally_tui::config::Config::load();
    persist_selection(&mut config, &id)?;
    write_stdout(&format!("Selected voice model {id}.{EOL}"));
    Ok(0)
}

pub async fn remove(input: &Input) -> anyhow::Result<i32> {
    let id = input.str("model").unwrap_or_default();
    let spec = models::model(&id)?;
    if !confirm(&format!("Remove voice model {} ({})?", spec.name, human_bytes(spec.bytes)), input.flag("yes")).await? {
        write_stdout(&format!("Cancelled.{EOL}"));
        return Ok(0);
    }
    let remove_id = id.clone();
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        // `models::remove` is idempotent; the CLI is not: removing something
        // that is not there is a mistake to report, not a silent success. The
        // check is the file's presence, not a verified install, so a corrupt
        // model can still be cleaned up.
        if !models::model_path(&remove_id)?.exists() {
            anyhow::bail!("voice model {remove_id} is not installed");
        }
        models::remove(&remove_id)
    })
    .await
    .context("voice remove task failed")??;
    // A note only: the selection is a preference, and a model removal does
    // not rewrite it behind the user's back.
    if effective_config().is_ok_and(|config| config.model == id) {
        write_stderr(&format!(
            "note: voice.model still selects {id}; choose another with `rally voice select <model>`.{EOL}"
        ));
    }
    write_stdout(&format!("Removed voice model {id}.{EOL}"));
    Ok(0)
}

pub async fn transcribe(input: &Input) -> anyhow::Result<i32> {
    let file = input.str("file").unwrap_or_default();
    let path = std::path::PathBuf::from(&file);
    let metadata = std::fs::metadata(&path).with_context(|| format!("reading {file}"))?;
    if !metadata.is_file() {
        anyhow::bail!("{file} is not a regular file");
    }
    // The same `voice.*` config the TUI reads, with this command's explicit
    // overrides. The backend is pinned to native: the CLI never starts the
    // external Python worker or installs anything.
    let cli = rally_tui::config::Config::load();
    let mut voice = cli.get("voice").cloned().unwrap_or_else(|| json!({}));
    let settings = voice
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("voice: expected an object in {}", cli.path.display()))?;
    settings.insert("backend".into(), json!("native"));
    if let Some(model) = input.str("model") {
        settings.insert("model".into(), json!(model));
    }
    if let Some(language) = input.str("language") {
        settings.insert("language".into(), json!(language));
    }
    if let Some(threads) = input.int("threads") {
        settings.insert("threads".into(), json!(threads));
    }
    let config = rally_voice::Config::try_from_value(Some(&json!({ "voice": voice })))?;
    models::model(&config.model)?;
    // Verify before starting the helper: a missing model is the common
    // failure and must not wait out a worker startup timeout.
    let model_id = config.model.clone();
    let hint = model_id.clone();
    let verified = tokio::task::spawn_blocking(move || models::verify(&model_id))
        .await
        .context("verifying the voice model")?;
    let _path = verified
        .with_context(|| format!("voice model {hint} is not installed or is corrupt; run `rally voice download {hint}`"))?;
    let started = std::time::Instant::now();
    let (cancel, guard) = cancel_pair();
    let wav = path.clone();
    let worker_cancel = Arc::clone(&cancel);
    let handle = tokio::task::spawn_blocking(move || {
        // Created, used and dropped on this worker thread: the warm worker
        // owns a child process whose bounded shutdown blocks, which must never
        // run on the async runtime.
        let worker = rally_voice::stt::SttWorker::new(config);
        let result = worker.transcribe_cancellable(&wav, worker_cancel.as_ref());
        worker.shutdown();
        result
    });
    match finish_on_stop(handle, &cancel).await {
        Finished::Done(result) => {
            drop(guard);
            let text = result.context("voice transcription task failed")??;
            let elapsed = started.elapsed();
            if input.flag("json") {
                write_stdout(&format!(
                    "{}{EOL}",
                    super::pretty(&json!({ "text": text, "elapsedMs": elapsed.as_millis() as u64 }))
                ));
            } else {
                write_stdout(&format!("{text}{EOL}"));
            }
            Ok(0)
        }
        Finished::Stopped { code, cleaned } => {
            if !cleaned {
                write_stderr(&format!(
                    "voice transcribe: the worker did not shut down in {}s; its helper exits when this process does.{EOL}",
                    CLEANUP_BUDGET.as_secs()
                ));
            }
            Ok(code)
        }
    }
}

/// One model's result in `rally voice bench`.
struct BenchRow {
    model: String,
    elapsed_ms: u64,
    transcript: Option<String>,
    error: Option<String>,
}

/// Audio duration in seconds from a WAV header, when it can be known.
///
/// Parses RIFF chunks (`fmt ` for the byte rate, `data` for the payload
/// size) without decoding audio. Anything unexpected \u{2014} not RIFF/WAVE,
/// RF64, a missing/truncated chunk, a zero byte rate \u{2014} is `None`, and
/// the bench then omits RTF instead of inventing a duration.
fn wav_duration_secs(path: &std::path::Path) -> Option<f64> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let mut header = [0u8; 12];
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return None;
    }
    let mut byte_rate: Option<u64> = None;
    let mut data_bytes: Option<u64> = None;
    loop {
        let mut chunk = [0u8; 8];
        if file.read_exact(&mut chunk).is_err() {
            break;
        }
        let size = u64::from(u32::from_le_bytes(chunk[4..8].try_into().ok()?));
        match &chunk[0..4] {
            b"fmt " => {
                if size < 16 {
                    return None;
                }
                // audioFormat(2) channels(2) sampleRate(4) byteRate(4) ...
                let mut fmt = [0u8; 16];
                file.read_exact(&mut fmt).ok()?;
                let rate = u64::from(u32::from_le_bytes(fmt[8..12].try_into().ok()?));
                if rate == 0 {
                    return None;
                }
                byte_rate = Some(rate);
                file.seek(SeekFrom::Current((size - 16 + size % 2) as i64)).ok()?;
            }
            b"data" => {
                // 0xFFFFFFFF is the streaming/RF64 placeholder, and a data
                // chunk claiming more bytes than the file holds is
                // truncated: both mean the duration is unknown, not a
                // number to invent RTF from.
                if size == u64::from(u32::MAX) {
                    return None;
                }
                let data_start = file.stream_position().ok()?;
                if data_start.checked_add(size).is_none_or(|end| end > file_len) {
                    return None;
                }
                data_bytes = Some(size);
                if byte_rate.is_some() {
                    break;
                }
                file.seek(SeekFrom::Current((size + size % 2) as i64)).ok()?;
            }
            _ => {
                file.seek(SeekFrom::Current((size + size % 2) as i64)).ok()?;
            }
        }
        if byte_rate.is_some() && data_bytes.is_some() {
            break;
        }
    }
    let seconds = data_bytes? as f64 / byte_rate? as f64;
    (seconds.is_finite() && seconds > 0.0).then_some(seconds)
}

/// `rally voice bench <file.wav>`: transcribe the same WAV with every
/// installed catalog model, sequentially, and report elapsed time, RTF
/// (elapsed / audio duration, when the WAV header gives one) and the
/// transcript per model. This is the honest way to compare models \u{2014}
/// including on a Darija recording (`--language ar`) \u{2014} on this machine,
/// instead of trusting qualitative speed/quality labels. Elapsed time
/// includes each model's worker start and model load, so the first model
/// is not directly comparable to a warm dictation.
///
/// Nothing is downloaded: with no installed model this fails with the
/// download hint. A model that errors is reported in its row and the rest
/// still run; the exit code is 1 if any model failed.
pub async fn bench(input: &Input) -> anyhow::Result<i32> {
    let file = input.str("file").unwrap_or_default();
    let path = std::path::PathBuf::from(&file);
    let metadata = std::fs::metadata(&path).with_context(|| format!("reading {file}"))?;
    if !metadata.is_file() {
        anyhow::bail!("{file} is not a regular file");
    }
    let installed = installed_models().await?;
    let specs: Vec<&'static models::ModelSpec> = models::catalog()
        .iter()
        .zip(&installed)
        .filter(|(_, installed)| **installed)
        .map(|(spec, _)| spec)
        .collect();
    if specs.is_empty() {
        anyhow::bail!(
            "no voice models installed; download one first, e.g. `rally voice download base --yes` (fast balanced: `small-q5`, best Arabic/French quality: `turbo-q5`), then re-run `rally voice bench {file}`"
        );
    }
    // One native config per installed model: the shared `voice.*` settings
    // with this command's language/threads overrides, exactly like
    // `voice transcribe`, only the model changes between runs.
    let cli = rally_tui::config::Config::load();
    let base_voice = cli.get("voice").cloned().unwrap_or_else(|| json!({}));
    if !base_voice.is_object() {
        anyhow::bail!("voice: expected an object in {}", cli.path.display());
    }
    let mut jobs: Vec<(String, rally_voice::Config)> = Vec::new();
    for spec in &specs {
        let mut voice = base_voice.clone();
        let settings = voice.as_object_mut().expect("checked object above");
        settings.insert("backend".into(), json!("native"));
        settings.insert("model".into(), json!(spec.id));
        // A custom modelDir would point every run at one directory's file;
        // bench is about Rally's verified installs, like `voice select`.
        // Pin the managed directory explicitly: removing modelDir alone
        // would let RALLY_VOICE_MODEL_DIR re-inject a custom directory in
        // Config::default, splitting installed-check from worker load.
        settings.insert(
            "modelDir".into(),
            json!(models::managed_model_dir().to_string_lossy()),
        );
        if let Some(language) = input.str("language") {
            settings.insert("language".into(), json!(language));
        }
        if let Some(threads) = input.int("threads") {
            settings.insert("threads".into(), json!(threads));
        }
        let config = rally_voice::Config::try_from_value(Some(&json!({ "voice": voice })))?;
        jobs.push((spec.id.to_string(), config));
    }
    let language = jobs[0].1.language.clone();
    let threads = jobs[0].1.threads;
    let audio_secs = wav_duration_secs(&path);
    let (cancel, guard) = cancel_pair();
    let wav = path.clone();
    let worker_cancel = Arc::clone(&cancel);
    let handle = tokio::task::spawn_blocking(move || {
        // Sequential on one blocking thread: models never compete for CPU,
        // so elapsed times stay comparable. Each worker is created, used
        // and shut down here, like `voice transcribe`.
        let mut rows: Vec<BenchRow> = Vec::new();
        for (model, config) in jobs {
            if worker_cancel.load(Ordering::SeqCst) {
                break;
            }
            let started = std::time::Instant::now();
            let worker = rally_voice::stt::SttWorker::new(config);
            let result = worker.transcribe_cancellable(&wav, worker_cancel.as_ref());
            worker.shutdown();
            let elapsed_ms = started.elapsed().as_millis() as u64;
            rows.push(match result {
                Ok(text) => BenchRow { model, elapsed_ms, transcript: Some(text), error: None },
                Err(error) => BenchRow {
                    model,
                    elapsed_ms,
                    transcript: None,
                    error: Some(format!("{error:#}")),
                },
            });
        }
        rows
    });
    let rows = match finish_on_stop(handle, &cancel).await {
        Finished::Done(result) => {
            drop(guard);
            result.context("voice bench task failed")?
        }
        Finished::Stopped { code, cleaned } => {
            if !cleaned {
                write_stderr(&format!(
                    "voice bench: the worker did not shut down in {}s; its helper exits when this process does.{EOL}",
                    CLEANUP_BUDGET.as_secs()
                ));
            }
            return Ok(code);
        }
    };
    let failed = rows.iter().any(|row| row.error.is_some());
    if input.flag("json") {
        let results: Vec<Value> = rows
            .iter()
            .map(|row| {
                let mut value = json!({
                    "model": row.model,
                    "elapsedMs": row.elapsed_ms,
                    "transcript": row.transcript,
                    "error": row.error,
                });
                if let Some(audio) = audio_secs {
                    value["rtf"] = json!(row.elapsed_ms as f64 / 1000.0 / audio);
                }
                value
            })
            .collect();
        let mut report = json!({
            "file": file,
            "language": language,
            "threads": threads,
            "note": "elapsedMs includes per-model worker start and model load; Darija is transcribed as Arabic (ar) and is unvalidated",
            "results": results,
        });
        if let Some(audio) = audio_secs {
            report["audioDurationSec"] = json!(audio);
        }
        write_stdout(&format!("{}{EOL}", super::pretty(&report)));
    } else {
        let mut lines = vec![format!(
            "VOICE BENCH {file} (language {language}, {threads} threads{})",
            match audio_secs {
                Some(audio) => format!(", audio {audio:.2}s"),
                None => ", audio duration unknown".to_string(),
            }
        )];
        for row in &rows {
            lines.push(format!(
                "{:<10} {:>8} ms{}",
                row.model,
                row.elapsed_ms,
                match audio_secs {
                    Some(audio) => format!("  RTF {:.3}", row.elapsed_ms as f64 / 1000.0 / audio),
                    None => String::new(),
                }
            ));
            match (&row.transcript, &row.error) {
                (Some(text), _) => lines.push(format!("  {text}")),
                (None, Some(error)) => lines.push(format!("  ERROR: {error}")),
                (None, None) => lines.push("  (no transcript)".to_string()),
            }
        }
        lines.push(String::new());
        lines.push(
            "Elapsed includes per-model worker start and model load. Darija is transcribed as Arabic (ar); stock Whisper is weak on Darija and unvalidated \u{2014} judge the transcripts above by ear."
                .to_string(),
        );
        write_stdout(&format!("{}{EOL}", lines.join(EOL)));
    }
    Ok(if failed { 1 } else { 0 })
}

/// Bytes in a short human form (decimal units, like model sizes are quoted).
fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// Download progress on stderr: one updating line on a terminal, one line per
/// 10% otherwise so a piped log stays readable.
struct ProgressPrinter {
    tty: bool,
    last_key: String,
}

impl ProgressPrinter {
    fn new() -> Self {
        use std::io::IsTerminal;
        Self { tty: std::io::stderr().is_terminal(), last_key: String::new() }
    }

    fn print(&mut self, progress: &DownloadProgress) {
        let (line, key) = match progress {
            DownloadProgress::Downloading { received, total } => {
                if *total == 0 {
                    (format!("downloading {}", human_bytes(*received)), "download:0".to_string())
                } else {
                    let percent = (*received).saturating_mul(100) / *total;
                    (
                        format!("downloading {percent}% ({}/{})", human_bytes(*received), human_bytes(*total)),
                        format!("download:{}", percent / 10),
                    )
                }
            }
            DownloadProgress::Verifying => ("verifying checksum".to_string(), "verifying".to_string()),
            DownloadProgress::Installed => ("installed".to_string(), "installed".to_string()),
            DownloadProgress::Cancelled => ("cancelled".to_string(), "cancelled".to_string()),
        };
        if self.tty {
            write_stderr(&format!("\r{line}\x1b[K"));
            if matches!(progress, DownloadProgress::Installed | DownloadProgress::Cancelled) {
                write_stderr(EOL);
            }
        } else if key != self.last_key {
            write_stderr(&format!("{line}{EOL}"));
        }
        self.last_key = key;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cancel_guard_sets_its_flag_on_drop() {
        let (flag, guard) = cancel_pair();
        assert!(!flag.load(Ordering::SeqCst));
        drop(guard);
        assert!(flag.load(Ordering::SeqCst), "dropping the future's guard must request cancellation");
    }

    #[test]
    fn bytes_are_short_and_honest() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(human_bytes(1_000), "1.0 KB");
        assert_eq!(human_bytes(77_691_713), "77.7 MB");
        assert_eq!(human_bytes(147_951_465), "148.0 MB");
        assert_eq!(human_bytes(487_601_967), "487.6 MB");
    }

    fn write_wav(path: &std::path::Path, sample_rate: u32, data_bytes: u32, extra_chunk: bool) {
        // 16-bit mono PCM: byteRate = sampleRate * 2.
        let byte_rate = sample_rate * 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&0u32.to_le_bytes()); // RIFF size, not parsed
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&byte_rate.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
        bytes.extend_from_slice(&16u16.to_le_bytes()); // bits
        if extra_chunk {
            // Odd-sized unknown chunk (with pad byte) before `data`.
            bytes.extend_from_slice(b"LIST");
            bytes.extend_from_slice(&3u32.to_le_bytes());
            bytes.extend_from_slice(b"abc\0");
        }
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_bytes.to_le_bytes());
        bytes.resize(bytes.len() + data_bytes as usize, 0);
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn wav_duration_comes_from_the_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 16_000, 32_000, false);
        assert_eq!(wav_duration_secs(&path), Some(1.0));
        write_wav(&path, 16_000, 48_000, true);
        assert_eq!(wav_duration_secs(&path), Some(1.5));
    }

    #[test]
    fn wav_duration_is_unknown_not_invented() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b.wav");
        std::fs::write(&path, b"not a wav file at all").unwrap();
        assert_eq!(wav_duration_secs(&path), None);
        std::fs::write(&path, b"RIFF").unwrap();
        assert_eq!(wav_duration_secs(&path), None);
        assert_eq!(wav_duration_secs(&dir.path().join("missing.wav")), None);
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
    }

    #[test]
    fn a_worker_that_finishes_is_returned() {
        runtime().block_on(async {
            let (flag, guard) = cancel_pair();
            let handle = tokio::task::spawn_blocking(|| 42);
            let finished =
                finish_on_stop_with(handle, &flag, std::future::pending::<&'static str>(), Duration::from_secs(5)).await;
            match finished {
                Finished::Done(result) => assert_eq!(result.unwrap(), 42),
                _ => panic!("expected the worker's own result"),
            }
            drop(guard);
        });
    }

    #[test]
    fn a_stop_signal_cancels_the_worker_and_waits_for_its_cleanup() {
        runtime().block_on(async {
            let (flag, guard) = cancel_pair();
            let worker_flag = Arc::clone(&flag);
            let handle = tokio::task::spawn_blocking(move || {
                while !worker_flag.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                "cleaned"
            });
            match finish_on_stop_with(handle, &flag, std::future::ready("SIGINT"), Duration::from_secs(5)).await {
                Finished::Stopped { code, cleaned } => {
                    assert_eq!(code, 130, "SIGINT keeps its exit code");
                    assert!(cleaned, "the worker saw the flag and finished its cleanup");
                }
                _ => panic!("expected a stopped outcome"),
            }
            assert!(flag.load(Ordering::SeqCst), "the stop set the cancel flag");
            drop(guard);
        });
    }

    #[test]
    fn a_stuck_worker_is_bounded_not_indefinite() {
        runtime().block_on(async {
            let (flag, guard) = cancel_pair();
            let handle = tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(200)));
            let started = std::time::Instant::now();
            match finish_on_stop_with(handle, &flag, std::future::ready("SIGTERM"), Duration::from_millis(20)).await {
                Finished::Stopped { code, cleaned } => {
                    assert_eq!(code, 143, "SIGTERM keeps its exit code");
                    assert!(!cleaned, "the budget expired before the worker ended");
                }
                _ => panic!("expected a stopped outcome"),
            }
            assert!(started.elapsed() < Duration::from_secs(1), "the wait is bounded by the budget");
            drop(guard);
        });
    }

    #[test]
    fn a_virtual_config_keeps_the_selection_in_memory() {
        let mut config = rally_tui::config::Config::from_value(json!({}));
        persist_selection(&mut config, "small").unwrap();
        assert_eq!(config.str("voice.model"), Some("small"));
        assert_eq!(config.str("voice.backend"), Some("native"));
        assert_eq!(config.str("voice.modelDir"), None);
    }

    #[test]
    fn selecting_a_managed_model_drops_the_legacy_backend_and_model_dir() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("cli.json");
        let original = "{\n  // keep me\n  \"theme\": { \"name\": \"nord\" },\n  \"voice\": { \"backend\": \"python\", \"python\": \"/opt/py\", \"model\": \"small.en\", \"modelDir\": \"/opt/old\", \"language\": \"fr\", \"sourceDir\": \"/opt/voice\" }\n}\n";
        std::fs::write(&file, original).unwrap();
        let mut config = rally_tui::config::Config::load_from(file.clone());
        persist_selection(&mut config, "base").unwrap();
        assert_eq!(config.str("voice.model"), Some("base"));
        assert_eq!(config.str("voice.backend"), Some("native"));
        assert_eq!(config.str("voice.modelDir"), None);
        let saved = std::fs::read_to_string(&file).unwrap();
        let value: Value = rally_tui::config::parse_jsonc(&saved).unwrap();
        assert_eq!(value["voice"]["model"], "base");
        assert_eq!(value["voice"]["backend"], "native");
        assert!(value["voice"].get("modelDir").is_none(), "the legacy model dir must be removed:\n{saved}");
        assert_eq!(value["voice"]["sourceDir"], "/opt/voice", "the legacy source setting is preserved");
        assert_eq!(value["voice"]["python"], "/opt/py", "the legacy python setting is preserved");
        assert_eq!(value["voice"]["language"], "fr", "unrelated voice preferences survive");
        assert_eq!(value["theme"]["name"], "nord");
        assert!(saved.contains("// keep me"), "comments survive:\n{saved}");
    }

    #[test]
    fn a_failed_config_write_is_reported_and_does_not_claim_the_selection() {
        let root = tempfile::tempdir().unwrap();
        // A regular file where a directory is needed: creating the config's
        // parent fails even for a privileged user, unlike a read-only mode.
        let blocker = root.path().join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        let mut config = rally_tui::config::Config::load_from(blocker.join("cli.json"));
        let before = config.raw.clone();
        let error = persist_selection(&mut config, "base").unwrap_err();
        assert!(format!("{error:#}").contains("voice"), "{error:#}");
        assert_eq!(config.raw, before, "a failed batch must not partially update the config");
    }
}
