//! Rally-owned speech-to-text models: the pinned catalog, private local
//! storage and verified, explicit downloads.
//!
//! The installable catalog is whisper.cpp models (`tiny`, `base`,
//! `small-q5`, `small`, `medium-q5`, `turbo-q5`), all multilingual: English
//! is one of their languages, so no `.en` variant is needed. A separate
//! benchmark-track candidate list ([`candidates`]) names other engines
//! (Parakeet, Nemotron, Qwen3-ASR, a Darija wav2vec2 experiment, Kokoro and
//! Piper TTS) that are *not* installable yet: they have no download path,
//! no pinned file and no runtime in Rally, and listing them must never be
//! read as support. Darija is unproven on every model here; stock Whisper
//! transcribes it as Arabic (`ar`) and is weak at it, so no entry claims
//! Darija support. Files live in one place, `<Global.data>/voice/models`, and nothing
//! here is downloaded at startup: [`download`] runs only when the user
//! explicitly asks for it, after a UI confirmation or a CLI `--yes`. Native
//! whisper inference itself is local and network-free.
//!
//! An install is a whole file whose size and SHA-256 match the pinned catalog
//! entry. A download goes to a private `.<filename>.part` next to the model,
//! is verified while streaming, fsynced and only then atomically renamed into
//! place. A crash, a cancel or a corrupt transfer therefore never replaces a
//! working install, and the next explicit download cleans up an owned stale
//! part file left by a killed process.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use sha2::{Digest, Sha256};

use rally_util::global::Global;

/// One Rally-supported, installable speech-to-text model.
///
/// Every entry is a multilingual whisper.cpp build; `bytes` and `sha256` pin
/// the exact upstream file, while `estimated_ram_mb` is a Rally estimate
/// (upstream unquantized figures scaled for q5), not a local measurement. The metadata fields (`engine`,
/// `languages`, `licence`, `recommended`, `speed_label`, `quality_label`,
/// `darija_note`) exist so a model chooser can filter and explain choices
/// PandaCode-style (language, speed, quality, size, licence, recommended)
/// without hard-coding copy per UI. `languages` lists the language codes
/// Rally surfaces and validates (`en`/`fr`/`ar`); the upstream models know
/// more languages than that, so it is a filter hint, not an exhaustive
/// upstream language list. Speed/quality labels are qualitative guidance,
/// not measured error rates: Rally has no local WER benchmark yet, which is
/// what `rally voice bench` is for.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ModelSpec {
    /// Stable short id used in config, the CLI and the TUI (`tiny`, `base`,
    /// `small-q5`, `small`, `medium-q5`, `turbo-q5`).
    pub id: &'static str,
    /// Human-readable name for the model chooser.
    pub name: &'static str,
    /// File name inside Rally's models directory.
    pub filename: &'static str,
    /// Exact size in bytes of the pinned upstream file.
    pub bytes: u64,
    /// Upstream estimate of the runtime memory use, in MB; not measured here.
    pub estimated_ram_mb: u64,
    /// Lowercase hex SHA-256 of the pinned upstream file.
    pub sha256: &'static str,
    /// Official HTTPS URL of the pinned file at a fixed upstream revision.
    pub url: &'static str,
    /// Inference engine that runs this file (`whisper.cpp` for the whole
    /// installable catalog today; candidates name their future engines).
    pub engine: &'static str,
    /// Language codes Rally surfaces for filtering (`en`, `fr`, `ar`).
    /// Not exhaustive for the upstream model; see the type docs.
    pub languages: &'static [&'static str],
    /// Licence of the model weights as published upstream.
    pub licence: &'static str,
    /// Whether the chooser should badge this as a recommended pick.
    pub recommended: bool,
    /// Qualitative speed guidance (`fastest`, `fast`, `moderate`, `slower`).
    pub speed_label: &'static str,
    /// Qualitative quality guidance; never a measured error rate.
    pub quality_label: &'static str,
    /// Honest Darija status for this model. Stock Whisper has no Darija
    /// mode: Darija speech is transcribed as Arabic (`ar`), quality is
    /// weak and unvalidated in Rally, and no entry may claim otherwise.
    pub darija_note: &'static str,
}

/// Shared Darija honesty note for every installable Whisper model.
const DARIJA_NOTE: &str = "Darija is transcribed as Arabic (ar); stock Whisper is weak on Darija and this is unvalidated in Rally \u{2014} test your own recording with `rally voice bench`";

/// The installable models, smallest first. `base` is the configured default.
///
/// This is a plain static table: reading it never touches the network or the
/// file system. Every URL pins the same upstream Hugging Face revision and
/// every file is verified by exact size and SHA-256 before install.
static CATALOG: [ModelSpec; 6] = [
    ModelSpec {
        id: "tiny",
        name: "Tiny (multilingual)",
        filename: "ggml-tiny.bin",
        bytes: 77_691_713,
        estimated_ram_mb: 273,
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny.bin",
        engine: "whisper.cpp",
        languages: &["en", "fr", "ar"],
        licence: "MIT",
        recommended: false,
        speed_label: "fastest",
        quality_label: "lowest \u{2014} quick tests only",
        darija_note: DARIJA_NOTE,
    },
    ModelSpec {
        id: "base",
        name: "Base (multilingual)",
        filename: "ggml-base.bin",
        bytes: 147_951_465,
        estimated_ram_mb: 388,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.bin",
        engine: "whisper.cpp",
        languages: &["en", "fr", "ar"],
        licence: "MIT",
        recommended: true,
        speed_label: "fast",
        quality_label: "basic \u{2014} the small default",
        darija_note: DARIJA_NOTE,
    },
    ModelSpec {
        id: "small-q5",
        name: "Small Q5 (fast, multilingual)",
        filename: "ggml-small-q5_1.bin",
        bytes: 190_085_487,
        estimated_ram_mb: 550,
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin",
        engine: "whisper.cpp",
        languages: &["en", "fr", "ar"],
        licence: "MIT",
        recommended: true,
        speed_label: "fast",
        quality_label: "good \u{2014} fast balanced pick",
        darija_note: DARIJA_NOTE,
    },
    ModelSpec {
        id: "small",
        name: "Small (multilingual)",
        filename: "ggml-small.bin",
        bytes: 487_601_967,
        estimated_ram_mb: 852,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small.bin",
        engine: "whisper.cpp",
        languages: &["en", "fr", "ar"],
        licence: "MIT",
        recommended: false,
        speed_label: "slower",
        quality_label: "good \u{2014} full precision, larger than small-q5",
        darija_note: DARIJA_NOTE,
    },
    ModelSpec {
        id: "medium-q5",
        name: "Medium Q5 (multilingual)",
        filename: "ggml-medium-q5_0.bin",
        bytes: 539_212_467,
        estimated_ram_mb: 1150,
        sha256: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-medium-q5_0.bin",
        engine: "whisper.cpp",
        languages: &["en", "fr", "ar"],
        licence: "MIT",
        recommended: false,
        speed_label: "slower",
        quality_label: "better \u{2014} especially French/Arabic",
        darija_note: DARIJA_NOTE,
    },
    ModelSpec {
        id: "turbo-q5",
        name: "Large v3 Turbo Q5 (best quality)",
        filename: "ggml-large-v3-turbo-q5_0.bin",
        bytes: 574_041_195,
        estimated_ram_mb: 1250,
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
        engine: "whisper.cpp",
        languages: &["en", "fr", "ar"],
        licence: "MIT",
        recommended: true,
        speed_label: "moderate \u{2014} fast for its size",
        quality_label: "best \u{2014} recommended for Arabic/French quality",
        darija_note: DARIJA_NOTE,
    },
];

/// The installable models, smallest first.
pub fn catalog() -> &'static [ModelSpec] {
    &CATALOG
}

/// One benchmark-track model Rally does *not* install or run yet.
///
/// Candidates exist so the chooser and the roadmap can be honest about what
/// is being evaluated (other STT engines, TTS voices) without pretending a
/// download or runtime exists: there is deliberately no `url`, `sha256` or
/// filename here, [`model`] never resolves a candidate id, and nothing in
/// the download path accepts one. A candidate graduates to [`ModelSpec`]
/// only after a pinned file, a licence check and a local benchmark
/// (including a Darija ear test where Darija is claimed upstream).
#[derive(Clone, Copy, Debug, Serialize)]
pub struct CandidateSpec {
    /// Stable short id; never accepted by [`model`] or the download path.
    pub id: &'static str,
    /// Human-readable name for the chooser's benchmark-track section.
    pub name: &'static str,
    /// `stt` (speech-to-text) or `tts` (text-to-speech).
    pub kind: &'static str,
    /// Engine that would run it (`transcribe.cpp / sherpa-onnx`, ...).
    pub engine: &'static str,
    /// Language codes claimed upstream (`en`, `fr`, `ar`, `ary` for
    /// Moroccan Darija). A claim to verify, not Rally-validated support.
    pub languages: &'static [&'static str],
    /// Licence as published upstream, or what still has to be verified.
    pub licence: &'static str,
    /// Honest status: why it is a candidate and what blocks installing it.
    pub status_note: &'static str,
    /// Rough size guidance; no download size is pinned yet.
    pub size_label: &'static str,
}

/// Benchmark-track candidates, STT first then TTS. Not installable.
static CANDIDATES: [CandidateSpec; 6] = [
    CandidateSpec {
        id: "parakeet-tdt-0.6b-v3",
        name: "Parakeet TDT 0.6B v3",
        kind: "stt",
        engine: "transcribe.cpp / sherpa-onnx",
        languages: &["en", "fr"],
        licence: "CC-BY-4.0",
        status_note: "Benchmark track, not installable yet: best EN/FR candidate via transcribe.cpp/sherpa-onnx; no Arabic, and Darija is not claimed or proven.",
        size_label: "~0.6B params; download size not pinned yet",
    },
    CandidateSpec {
        id: "nemotron-3.5-streaming",
        name: "Nemotron 3.5 ASR Streaming",
        kind: "stt",
        engine: "transcribe.cpp / sherpa-onnx (streaming)",
        languages: &["en", "fr", "ar"],
        licence: "Verify before use",
        status_note: "Benchmark track, not installable yet: streaming EN/FR/AR candidate; licence and Arabic quality must be verified, Darija unproven.",
        size_label: "Size not pinned yet",
    },
    CandidateSpec {
        id: "qwen3-asr-0.6b",
        name: "Qwen3-ASR 0.6B",
        kind: "stt",
        engine: "transcribe.cpp / sherpa-onnx",
        languages: &["en", "fr", "ar"],
        licence: "Apache-2.0",
        status_note: "Benchmark track, not installable yet: EN/FR/AR candidate to benchmark against Whisper turbo-q5; Darija unproven.",
        size_label: "~0.6B params; download size not pinned yet",
    },
    CandidateSpec {
        id: "wav2vec2-darija",
        name: "wav2vec2 Darija (experiment)",
        kind: "stt",
        engine: "wav2vec2 (runtime TBD)",
        languages: &["ary"],
        licence: "Apache-2.0 (claimed; provenance audit required)",
        status_note: "Experiment only, not installable: Darija fine-tune needing a provenance/licence audit and a real Darija ear test before any claim.",
        size_label: "Size not pinned yet",
    },
    CandidateSpec {
        id: "kokoro-82m",
        name: "Kokoro 82M (TTS)",
        kind: "tts",
        engine: "Kokoro (ONNX)",
        languages: &["en", "fr"],
        licence: "Apache-2.0",
        status_note: "Benchmark track, not installable yet: EN/FR text-to-speech; no Arabic voice, so no Darija TTS claim.",
        size_label: "~82M params; download size not pinned yet",
    },
    CandidateSpec {
        id: "piper-ar-jo",
        name: "Piper Arabic (Jordan) (TTS)",
        kind: "tts",
        engine: "Piper",
        languages: &["ar"],
        licence: "Per-voice licence; verify before use",
        status_note: "Benchmark track, not installable yet: Arabic MSA (Jordanian) text-to-speech, not Darija; each Piper voice carries its own licence.",
        size_label: "Per-voice size not pinned yet",
    },
];

/// The benchmark-track candidates. Reading this never touches the network
/// or the file system, and no candidate can be downloaded or selected.
pub fn candidates() -> &'static [CandidateSpec] {
    &CANDIDATES
}

/// Look one model up by id.
///
/// The id is only ever matched against the static catalog, never joined into a
/// path, so an id such as `../x` is simply unknown.
pub fn model(id: &str) -> Result<&'static ModelSpec> {
    CATALOG
        .iter()
        .find(|spec| spec.id == id)
        .ok_or_else(|| unknown_model(id))
}

fn unknown_model(id: &str) -> anyhow::Error {
    let available = CATALOG
        .iter()
        .map(|spec| spec.id)
        .collect::<Vec<_>>()
        .join(", ");
    anyhow!(
        "unknown voice model `{id}`; available models: {available} (choose one in /voice or run `rally voice list`)"
    )
}

/// Progress of one [`download`].
///
/// `Downloading` is reported once with `received` 0 and then after each read
/// chunk, so a caller can render a bounded-rate progress bar.
#[derive(Clone, Debug)]
pub enum DownloadProgress {
    /// Bytes received so far out of the pinned total.
    Downloading { received: u64, total: u64 },
    /// The transfer is complete and the file is being checked.
    Verifying,
    /// The verified model is installed at its catalog path.
    Installed,
    /// The caller's cancel flag stopped the download; nothing was installed.
    Cancelled,
}

/// The one directory Rally keeps voice models in, `<data>/voice/models`.
/// Public so callers that must pin a worker to Rally's verified installs
/// (e.g. `rally voice bench`) can name it explicitly instead of relying on
/// environment/config defaults.
pub fn managed_model_dir() -> PathBuf {
    models_dir()
}

fn models_dir() -> PathBuf {
    Global::resolve().data.join("voice").join("models")
}

fn model_path_in(root: &Path, spec: &ModelSpec) -> PathBuf {
    root.join(spec.filename)
}

/// Where the model file for `id` lives (whether or not it is installed).
///
/// Unknown ids are an error; the returned path is always directly inside
/// Rally's own models directory.
pub fn model_path(id: &str) -> Result<PathBuf> {
    let spec = model(id)?;
    Ok(model_path_in(&models_dir(), spec))
}

/// Whether `id` is currently installed, i.e. a complete regular file with the
/// pinned size and SHA-256 is present at Rally's own catalog path.
///
/// This can read and hash the whole file (hundreds of MiB), so UI callers must
/// run it on a background thread. Unknown ids are simply `false`.
///
/// There is deliberately no cached "verified" receipt: a receipt could go
/// stale if the file changed underneath it, so the bytes are checked every
/// time (correctness first). A symlink is not an install.
pub fn is_installed(id: &str) -> bool {
    let Ok(spec) = model(id) else {
        return false;
    };
    is_installed_in(&models_dir(), spec)
}

fn is_installed_in(root: &Path, spec: &ModelSpec) -> bool {
    verify_managed(spec, &model_path_in(root, spec)).is_ok()
}

/// Check the installed model for `id` and return its path.
///
/// A missing or mismatching model is an actionable error pointing at `/voice`.
pub fn verify(id: &str) -> Result<PathBuf> {
    let path = model_path(id)?;
    let spec = model(id)?;
    verify_managed(spec, &path)?;
    Ok(path)
}

/// Check an explicit model file against the pinned catalog entry for `id`.
///
/// Read-only: it never writes, renames or deletes anything. It is meant for
/// callers that already have a path (the native worker receives one on its
/// command line) and want the same exact size and SHA-256 check Rally applies
/// to its own installs. The path may live outside Rally's models directory
/// because the check is non-destructive and pins the file contents; it is read
/// as given, so a symlink is followed. Managed installs ([`is_installed`],
/// [`verify`]) refuse symlinks instead.
pub fn verify_path(id: &str, path: &Path) -> Result<()> {
    let spec = model(id)?;
    verify_explicit(spec, path)
}

/// A managed install: the catalog path must be a regular file, never a
/// symlink, so a link cannot make foreign storage look installed.
fn verify_managed(spec: &ModelSpec, path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => not_installed(spec, path),
        _ => anyhow!(
            "voice model `{}`: cannot read {}: {error}",
            spec.id,
            path.display()
        ),
    })?;
    if metadata.file_type().is_symlink() {
        bail!(
            "voice model `{}`: {} is a symbolic link; remove it with `rally voice remove {} --yes` and download it again from /voice",
            spec.id,
            path.display(),
            spec.id
        );
    }
    if !metadata.is_file() {
        bail!(
            "voice model `{}`: {} is not a regular file; download it again from /voice",
            spec.id,
            path.display()
        );
    }
    verify_contents(spec, path, metadata.len())
}

/// An explicit, caller-provided path: read-only, so it is read as given.
fn verify_explicit(spec: &ModelSpec, path: &Path) -> Result<()> {
    let metadata = fs::metadata(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => not_installed(spec, path),
        _ => anyhow!(
            "voice model `{}`: cannot read {}: {error}",
            spec.id,
            path.display()
        ),
    })?;
    if !metadata.is_file() {
        bail!(
            "voice model `{}`: {} is not a regular file; choose another path",
            spec.id,
            path.display()
        );
    }
    verify_contents(spec, path, metadata.len())
}

fn verify_contents(spec: &ModelSpec, path: &Path, size: u64) -> Result<()> {
    if size != spec.bytes {
        bail!(
            "voice model `{}`: {} has {size} bytes but the catalog pins {}; remove it with `rally voice remove {} --yes` and download it again from /voice",
            spec.id,
            path.display(),
            spec.bytes,
            spec.id
        );
    }
    let digest = hash_file(spec, path)?;
    if digest.as_str() != spec.sha256 {
        bail!(
            "voice model `{}`: {} failed its SHA-256 check (expected {}, got {digest}); remove it with `rally voice remove {} --yes` and download it again from /voice",
            spec.id,
            path.display(),
            spec.sha256,
            spec.id
        );
    }
    Ok(())
}

fn not_installed(spec: &ModelSpec, path: &Path) -> anyhow::Error {
    anyhow!(
        "voice model `{}` is not installed at {}; download it with `rally voice download {} --yes` or from /voice",
        spec.id,
        path.display(),
        spec.id
    )
}

/// Hash a file, bounded by the pinned size.
///
/// The caller checks the metadata size first, but the file can change between
/// that check and the reads (or keep growing while it is hashed), so the
/// streamed total is capped at `spec.bytes` and must end exactly there.
fn hash_file(spec: &ModelSpec, path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| {
        format!(
            "voice model `{}`: cannot open {}",
            spec.id,
            path.display()
        )
    })?;
    let mut hasher = Sha256::new();
    let mut hashed = 0u64;
    let mut buffer = [0u8; READ_BUFFER];
    loop {
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "voice model `{}`: cannot hash {}",
                        spec.id,
                        path.display()
                    )
                });
            }
        };
        hashed += read as u64;
        if hashed > spec.bytes {
            bail!(
                "voice model `{}`: {} grew past the pinned {} bytes while it was read; refusing it",
                spec.id,
                path.display(),
                spec.bytes
            );
        }
        hasher.update(&buffer[..read]);
    }
    if hashed != spec.bytes {
        bail!(
            "voice model `{}`: {} changed while it was read ({} of {} bytes); refusing it",
            spec.id,
            path.display(),
            hashed,
            spec.bytes
        );
    }
    Ok(hex::encode(hasher.finalize()))
}

// ---------------------------------------------------------------------------
// Per-model cross-process lock
// ---------------------------------------------------------------------------

/// An OS advisory lock on one model's lock file.
///
/// The lock file (`.<filename>.lock`) is tiny, stays behind on purpose and is
/// never deleted: deleting a locked file would let a second process lock a new
/// inode and run concurrently. The lock itself is released by the OS when the
/// process exits, including after SIGKILL, so there is no stale pid file that
/// could block forever.
struct ModelLock {
    file: File,
}

impl ModelLock {
    fn acquire(root: &Path, spec: &ModelSpec) -> Result<Self> {
        let path = lock_path(root, spec);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options.open(&path).with_context(|| {
            format!(
                "voice model `{}`: cannot open lock {}",
                spec.id,
                path.display()
            )
        })?;
        let locked = try_lock_exclusive(&file).with_context(|| {
            format!(
                "voice model `{}`: cannot lock {}",
                spec.id,
                path.display()
            )
        })?;
        if !locked {
            bail!(
                "another rally process is already downloading or removing voice model `{}`; wait for it to finish and retry",
                spec.id
            );
        }
        Ok(Self { file })
    }
}

impl Drop for ModelLock {
    fn drop(&mut self) {
        let _ = unlock(&self.file);
    }
}

fn lock_path(root: &Path, spec: &ModelSpec) -> PathBuf {
    root.join(format!(".{}.lock", spec.filename))
}

#[cfg(unix)]
fn try_lock_exclusive(file: &File) -> io::Result<bool> {
    use std::os::unix::io::AsRawFd;

    // SAFETY: flock only needs a valid fd; `file` owns it for the call.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if result == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(error)
    }
}

#[cfg(unix)]
fn unlock(file: &File) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;

    // SAFETY: flock only needs a valid fd; `file` owns it for the call.
    let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn try_lock_exclusive(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(not(unix))]
fn unlock(file: &File) -> io::Result<()> {
    file.unlock()
}

/// Create (or check) Rally's private models directory.
///
/// A symlink, a non-directory or a directory owned by somebody else is refused
/// rather than followed.
fn ensure_models_dir(root: &Path) -> Result<()> {
    match fs::symlink_metadata(root) {
        Ok(metadata) => {
            if !metadata.file_type().is_dir() {
                bail!(
                    "voice models directory {} is not a real directory; refusing to use it",
                    root.display()
                );
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;

                let owner = metadata.uid();
                // SAFETY: geteuid has no preconditions.
                let current = unsafe { libc::geteuid() };
                if owner != current {
                    bail!(
                        "voice models directory {} is owned by uid {owner}, not by you (uid {current})",
                        root.display()
                    );
                }
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(root).with_context(|| {
                format!("cannot create voice models directory {}", root.display())
            })
        }
        Err(error) => Err(error).with_context(|| {
            format!("cannot inspect voice models directory {}", root.display())
        }),
    }
}

// ---------------------------------------------------------------------------
// Remove
// ---------------------------------------------------------------------------

/// Remove an installed model (and its own partial download).
///
/// Only this model's catalog file and `.<filename>.part` are touched: other
/// models, the config and the database are left alone. Removing a model that
/// is not installed is a successful no-op.
pub fn remove(id: &str) -> Result<()> {
    let spec = model(id)?;
    remove_in(&models_dir(), spec)
}

fn remove_in(root: &Path, spec: &ModelSpec) -> Result<()> {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("cannot inspect {}", root.display()));
        }
        Ok(metadata) if !metadata.file_type().is_dir() => {
            bail!(
                "voice models directory {} is not a real directory; refusing to use it",
                root.display()
            );
        }
        Ok(_) => {}
    }
    let _lock = ModelLock::acquire(root, spec)?;
    remove_file_if_present(&model_path_in(root, spec))?;
    remove_owned_part(root, spec);
    Ok(())
}

fn remove_file_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("cannot remove {}", path.display())),
    }
}

/// Remove our own part file, never a symlink or another kind of file.
fn remove_owned_part(root: &Path, spec: &ModelSpec) {
    let path = part_path(root, spec);
    if let Ok(metadata) = fs::symlink_metadata(&path) {
        if metadata.file_type().is_file() {
            let _ = fs::remove_file(&path);
        }
    }
}

// ---------------------------------------------------------------------------
// Download
// ---------------------------------------------------------------------------

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Per socket read/write timeout; also bounds how long a cancel can wait.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const MAX_REDIRECTS: usize = 5;
const READ_BUFFER: usize = 64 * 1024;

struct DownloadOptions {
    connect_timeout: Duration,
    read_timeout: Duration,
    total_timeout: Duration,
    /// Test-only escape hatch for the local mock server; production is HTTPS.
    allow_http: bool,
}

impl DownloadOptions {
    fn production() -> Self {
        Self {
            connect_timeout: CONNECT_TIMEOUT,
            read_timeout: READ_TIMEOUT,
            total_timeout: TOTAL_TIMEOUT,
            allow_http: false,
        }
    }
}

/// Download and install one model, reporting progress as it goes.
///
/// This is a blocking call: run it on a worker thread (`spawn_blocking` or a
/// plain thread), never on the TUI thread. It performs network I/O only when
/// the caller explicitly asks for it, and it writes only inside Rally's own
/// models directory.
///
/// A verified install is returned immediately without touching the network.
/// An existing file that does not match the pinned catalog entry is never
/// overwritten: remove it first. `cancel` is polled between read chunks and
/// again before the atomic rename, so a cancelled or failed download leaves
/// the previous install intact and removes its partial file.
pub fn download(
    id: &str,
    cancel: &AtomicBool,
    progress: impl FnMut(DownloadProgress),
) -> Result<PathBuf> {
    let spec = model(id)?;
    let mut progress = progress;
    download_spec(
        &models_dir(),
        spec,
        spec.url,
        cancel,
        &mut progress,
        &DownloadOptions::production(),
    )
}

fn download_spec(
    root: &Path,
    spec: &ModelSpec,
    url: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(DownloadProgress),
    options: &DownloadOptions,
) -> Result<PathBuf> {
    if cancel.load(Ordering::SeqCst) {
        progress(DownloadProgress::Cancelled);
        bail!("download of voice model `{}` was cancelled", spec.id);
    }
    ensure_models_dir(root)?;
    let _lock = ModelLock::acquire(root, spec)?;
    let final_path = model_path_in(root, spec);
    match fs::symlink_metadata(&final_path) {
        Ok(_) => {
            if verify_managed(spec, &final_path).is_ok() {
                progress(DownloadProgress::Installed);
                return Ok(final_path);
            }
            bail!(
                "voice model `{}` already exists at {} but does not match the pinned file; remove it with `rally voice remove {} --yes` and download it again from /voice",
                spec.id,
                final_path.display(),
                spec.id
            );
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("cannot inspect {}", final_path.display()));
        }
    }
    // Clean an owned stale part before any network work: a killed process
    // cannot have left a live writer behind while we hold the model lock.
    prepare_part(root, spec)?;

    let client = build_client(options)?;
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .send()
        .map_err(|error| {
            anyhow!(
                "voice model `{}`: download failed: {}",
                spec.id,
                error.without_url()
            )
        })?;
    let status = response.status();
    if !status.is_success() {
        bail!(
            "voice model `{}`: download failed with HTTP {}; try again later or check /voice",
            spec.id,
            status.as_u16()
        );
    }
    if let Some(announced) = response.content_length() {
        if announced != spec.bytes {
            bail!(
                "voice model `{}`: the server announced {announced} bytes but the catalog pins {}; refusing the download",
                spec.id,
                spec.bytes
            );
        }
    }
    install_verified(
        root,
        spec,
        &mut response,
        cancel,
        progress,
        options.total_timeout,
    )
}

fn build_client(options: &DownloadOptions) -> Result<reqwest::blocking::Client> {
    let allow_http = options.allow_http;
    let redirect = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.stop();
        }
        let scheme = attempt.url().scheme();
        if scheme == "https" || (allow_http && scheme == "http") {
            attempt.follow()
        } else {
            // Refuse a downgrade (and any other scheme): the pinned host only
            // ever redirects to HTTPS, and a URL is never logged with its
            // query (the CDN signature lives there).
            attempt.stop()
        }
    });
    reqwest::blocking::Client::builder()
        .connect_timeout(options.connect_timeout)
        .timeout(options.read_timeout)
        .redirect(redirect)
        .user_agent(concat!("rally/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("cannot build the voice model download client")
}

/// Stream `source` into a verified part file and publish it atomically.
///
/// Split from [`download_spec`] so deterministic tests can drive it with an
/// in-memory reader instead of a socket. The final rename happens only after
/// the exact size and SHA-256 check, an fsync, and one last cancel check.
fn install_verified(
    root: &Path,
    spec: &ModelSpec,
    source: &mut dyn Read,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(DownloadProgress),
    total_timeout: Duration,
) -> Result<PathBuf> {
    ensure_models_dir(root)?;
    let final_path = model_path_in(root, spec);
    let part_path = prepare_part(root, spec)?;
    let mut part = PartFile::create(part_path)?;
    let part_display = part.path().display().to_string();
    let outcome = (|| -> Result<PathBuf> {
        progress(DownloadProgress::Downloading {
            received: 0,
            total: spec.bytes,
        });
        let started = Instant::now();
        let mut received = 0u64;
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; READ_BUFFER];
        loop {
            if cancel.load(Ordering::SeqCst) {
                bail!("download of voice model `{}` was cancelled", spec.id);
            }
            if started.elapsed() > total_timeout {
                bail!(
                    "voice model `{}`: download timed out after {} seconds",
                    spec.id,
                    total_timeout.as_secs()
                );
            }
            let read = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    return Err(anyhow!(
                        "voice model `{}`: download failed: {error}",
                        spec.id
                    ));
                }
            };
            received += read as u64;
            if received > spec.bytes {
                bail!(
                    "voice model `{}`: the server sent more than the pinned {} bytes; refusing the download",
                    spec.id,
                    spec.bytes
                );
            }
            hasher.update(&buffer[..read]);
            part.file_mut()
                .write_all(&buffer[..read])
                .with_context(|| format!("cannot write {part_display}"))?;
            progress(DownloadProgress::Downloading {
                received,
                total: spec.bytes,
            });
        }
        if received != spec.bytes {
            bail!(
                "voice model `{}`: the download ended after {received} of {} bytes; try again from /voice",
                spec.id,
                spec.bytes
            );
        }
        progress(DownloadProgress::Verifying);
        if cancel.load(Ordering::SeqCst) {
            bail!("download of voice model `{}` was cancelled", spec.id);
        }
        let digest = hex::encode(hasher.finalize());
        if digest.as_str() != spec.sha256 {
            bail!(
                "voice model `{}`: downloaded file failed its SHA-256 check (expected {}, got {digest}); nothing was installed",
                spec.id,
                spec.sha256
            );
        }
        part.file_mut()
            .sync_all()
            .with_context(|| format!("cannot flush {part_display}"))?;
        part.close();
        if cancel.load(Ordering::SeqCst) {
            bail!("download of voice model `{}` was cancelled", spec.id);
        }
        fs::rename(part.path(), &final_path).with_context(|| {
            format!(
                "voice model `{}`: cannot install {}",
                spec.id,
                final_path.display()
            )
        })?;
        part.published();
        sync_dir(root)?;
        progress(DownloadProgress::Installed);
        Ok(final_path)
    })();
    if outcome.is_err() && cancel.load(Ordering::SeqCst) {
        progress(DownloadProgress::Cancelled);
    }
    outcome
}

fn part_path(root: &Path, spec: &ModelSpec) -> PathBuf {
    root.join(format!(".{}.part", spec.filename))
}

/// Clean an owned stale part file left by a killed process.
///
/// Safe because the per-model lock is held, so no other rally process can be
/// writing it. Anything that is not a regular file (a symlink, a directory) is
/// refused instead of deleted.
fn prepare_part(root: &Path, spec: &ModelSpec) -> Result<PathBuf> {
    let path = part_path(root, spec);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if metadata.file_type().is_file() {
                fs::remove_file(&path).with_context(|| {
                    format!(
                        "voice model `{}`: cannot clean the stale partial download {}",
                        spec.id,
                        path.display()
                    )
                })?;
            } else {
                bail!(
                    "voice model `{}`: {} exists but is not a regular file; refusing to touch it",
                    spec.id,
                    path.display()
                );
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| {
                format!(
                    "voice model `{}`: cannot inspect {}",
                    spec.id,
                    path.display()
                )
            });
        }
    }
    Ok(path)
}

/// The private part file, removed on drop unless it was published.
struct PartFile {
    path: PathBuf,
    file: Option<File>,
    published: bool,
}

impl PartFile {
    fn create(path: PathBuf) -> Result<Self> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = options
            .open(&path)
            .with_context(|| format!("cannot create {}", path.display()))?;
        Ok(Self {
            path,
            file: Some(file),
            published: false,
        })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn file_mut(&mut self) -> &mut File {
        self.file.as_mut().expect("part file is open")
    }

    /// Close the file before the rename; the kernel needs no open handle.
    fn close(&mut self) {
        self.file.take();
    }

    fn published(&mut self) {
        self.published = true;
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        self.file.take();
        if !self.published {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(unix)]
fn sync_dir(path: &Path) -> Result<()> {
    let directory = File::open(path)
        .with_context(|| format!("cannot open {} to flush it", path.display()))?;
    directory
        .sync_all()
        .with_context(|| format!("cannot flush {}", path.display()))
}

#[cfg(not(unix))]
fn sync_dir(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::AtomicU64;
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    use std::thread::JoinHandle;

    use super::*;

    static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(1);

    const UNREACHABLE: &str = "http://127.0.0.1:1/never.bin";

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rally-voice-models-{tag}-{}-{}",
            std::process::id(),
            NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fixture(payload: &[u8]) -> ModelSpec {
        ModelSpec {
            id: "fixture",
            name: "Fixture",
            filename: "ggml-fixture.bin",
            bytes: payload.len() as u64,
            estimated_ram_mb: 1,
            sha256: leaked(hex::encode(Sha256::digest(payload))),
            url: "https://example.invalid/ggml-fixture.bin",
            engine: "whisper.cpp",
            languages: &["en", "fr", "ar"],
            licence: "MIT",
            recommended: false,
            speed_label: "fast",
            quality_label: "fixture",
            darija_note: DARIJA_NOTE,
        }
    }

    fn leaked(value: String) -> &'static str {
        &*Box::leak(value.into_boxed_str())
    }

    fn options() -> DownloadOptions {
        DownloadOptions {
            connect_timeout: Duration::from_secs(2),
            read_timeout: Duration::from_secs(2),
            total_timeout: Duration::from_secs(30),
            allow_http: true,
        }
    }

    // -- tiny local HTTP server (tests only, plain HTTP to 127.0.0.1) --------

    type Handler = Box<dyn FnOnce(TcpStream) + Send>;

    struct Server {
        url: String,
        handle: JoinHandle<()>,
    }

    impl Server {
        fn new(handlers: Vec<Handler>) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let addr = listener.local_addr().unwrap();
            let handle = std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(10);
                for handler in handlers {
                    loop {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                stream.set_nonblocking(false).unwrap();
                                handler(stream);
                                break;
                            }
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                                if Instant::now() >= deadline {
                                    panic!("mock server: timed out waiting for a request");
                                }
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            Err(error) => panic!("mock server: {error}"),
                        }
                    }
                }
            });
            Self {
                url: format!("http://{addr}/ggml-fixture.bin"),
                handle,
            }
        }

        fn wait(self) {
            self.handle.join().unwrap();
        }
    }

    fn read_request(stream: &mut TcpStream) -> String {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&request).into_owned()
    }

    fn respond(
        stream: &mut TcpStream,
        status: &str,
        headers: &[(&str, String)],
        body: &[u8],
    ) {
        let mut head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        // The client may already have stopped reading (cancel), so a write
        // error is expected there and must not panic the server thread.
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(body);
        let _ = stream.flush();
    }

    fn ok(body: Vec<u8>) -> Handler {
        Box::new(move |mut stream| {
            let request = read_request(&mut stream);
            assert!(request.starts_with("GET "), "{request}");
            respond(&mut stream, "200 OK", &[], &body);
        })
    }

    fn status(code: &'static str) -> Handler {
        Box::new(move |mut stream| {
            read_request(&mut stream);
            respond(&mut stream, code, &[], b"");
        })
    }

    fn announced(total: u64) -> Handler {
        Box::new(move |mut stream| {
            read_request(&mut stream);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.flush();
        })
    }

    fn redirect(location: String) -> Handler {
        Box::new(move |mut stream| {
            read_request(&mut stream);
            respond(
                &mut stream,
                "302 Found",
                &[("Location", location.clone())],
                b"",
            );
        })
    }

    /// No `Content-Length`: the body ends when the connection closes.
    fn close_delimited(body: Vec<u8>) -> Handler {
        Box::new(move |mut stream| {
            read_request(&mut stream);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        })
    }

    fn stalled() -> Handler {
        Box::new(|mut stream| {
            read_request(&mut stream);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\npartial",
            );
            let _ = stream.flush();
            std::thread::sleep(Duration::from_millis(500));
        })
    }

    fn gated(
        body: Vec<u8>,
        started: mpsc::Sender<()>,
        release: Arc<(Mutex<bool>, Condvar)>,
    ) -> Handler {
        Box::new(move |mut stream| {
            read_request(&mut stream);
            started.send(()).unwrap();
            let (lock, condvar) = &*release;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = condvar.wait(released).unwrap();
            }
            drop(released);
            respond(&mut stream, "200 OK", &[], &body);
        })
    }

    // -- catalog and paths --------------------------------------------------

    #[test]
    fn catalog_is_pinned_multilingual_and_static() {
        let catalog = catalog();
        assert_eq!(catalog.len(), 6);
        let ids: Vec<_> = catalog.iter().map(|spec| spec.id).collect();
        assert_eq!(
            ids,
            vec!["tiny", "base", "small-q5", "small", "medium-q5", "turbo-q5"]
        );
        for spec in catalog {
            assert!(
                spec.filename.starts_with("ggml-") && spec.filename.ends_with(".bin"),
                "{}",
                spec.filename
            );
            assert_eq!(spec.engine, "whisper.cpp");
            assert_eq!(spec.languages, &["en", "fr", "ar"]);
            assert_eq!(spec.licence, "MIT");
            assert!(!spec.speed_label.is_empty() && !spec.quality_label.is_empty());
            assert!(spec.darija_note.contains("unvalidated"), "{}", spec.darija_note);
            assert_eq!(spec.sha256.len(), 64);
            assert!(
                spec.sha256
                    .chars()
                    .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
                "{}",
                spec.sha256
            );
            assert!(spec.url.starts_with(
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/"
            ));
            assert!(spec.url.ends_with(spec.filename));
            assert!(spec.bytes > 0);
            assert!(spec.estimated_ram_mb > 0);
        }
        assert_eq!(model("base").unwrap().bytes, 147_951_465);
    }

    #[test]
    fn model_paths_are_plain_files_under_the_root() {
        let root = scratch("paths");
        for spec in catalog() {
            let path = model_path_in(&root, spec);
            assert_eq!(path.parent().unwrap(), root.as_path());
            assert_eq!(path.file_name().unwrap().to_str().unwrap(), spec.filename);
            assert!(!spec.filename.contains(['/', '\\']));
            assert!(!spec.id.contains(['/', '\\']));
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn unknown_ids_are_actionable() {
        for id in ["", "medium", "../ggml-base.bin", "base.en", "base/../base"] {
            let error = model(id).unwrap_err().to_string();
            assert!(error.contains("unknown voice model"), "{error}");
            assert!(error.contains("/voice"), "{error}");
        }
    }

    // -- verification -------------------------------------------------------

    #[test]
    fn verify_path_accepts_only_the_exact_pinned_file() {
        let payload = b"rally voice fixture payload".repeat(4);
        let spec = fixture(&payload);
        let root = scratch("verify");
        let path = model_path_in(&root, &spec);

        assert!(verify_explicit(&spec, &path).is_err(), "missing file");
        fs::write(&path, &payload).unwrap();
        verify_explicit(&spec, &path).unwrap();

        let mut tampered = payload.clone();
        tampered[0] ^= 0xFF;
        fs::write(&path, &tampered).unwrap();
        let error = verify_explicit(&spec, &path).unwrap_err().to_string();
        assert!(error.contains("SHA-256"), "{error}");
        assert!(error.contains("/voice"), "{error}");

        fs::write(&path, &payload[..payload.len() - 1]).unwrap();
        let error = verify_explicit(&spec, &path).unwrap_err().to_string();
        assert!(error.contains("bytes"), "{error}");

        fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let error = verify_explicit(&spec, &path).unwrap_err().to_string();
        assert!(error.contains("not a regular file"), "{error}");

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn managed_verification_rejects_symlinks() {
        let payload = b"managed fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("managed-symlink");
        let target = root.join("target.bin");
        fs::write(&target, &payload).unwrap();
        let path = model_path_in(&root, &spec);
        std::os::unix::fs::symlink(&target, &path).unwrap();

        let error = verify_managed(&spec, &path).unwrap_err().to_string();
        assert!(error.contains("symbolic link"), "{error}");
        assert!(error.contains("/voice"), "{error}");
        assert!(!is_installed_in(&root, &spec));
        // The explicit, read-only check reads the path as given.
        verify_explicit(&spec, &path).unwrap();

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn hashing_is_bounded_by_the_pinned_size() {
        let payload = b"0123456789".to_vec();
        let spec = fixture(&payload[..4]);
        let root = scratch("bounded");
        let path = model_path_in(&root, &spec);

        fs::write(&path, &payload).unwrap();
        let error = hash_file(&spec, &path).unwrap_err().to_string();
        assert!(error.contains("grew past"), "{error}");

        fs::write(&path, &payload[..2]).unwrap();
        let error = hash_file(&spec, &path).unwrap_err().to_string();
        assert!(error.contains("changed while it was read"), "{error}");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn available_and_installed_are_distinct() {
        let payload = b"fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("installed");
        let path = model_path_in(&root, &spec);
        assert!(!is_installed_in(&root, &spec), "available, not installed");
        fs::write(&path, &payload).unwrap();
        assert!(is_installed_in(&root, &spec), "installed");
        fs::write(&path, b"tampered").unwrap();
        assert!(!is_installed_in(&root, &spec), "corrupt install is not installed");
        let _ = fs::remove_dir_all(root);
    }

    // -- install and download ----------------------------------------------

    #[test]
    fn install_writes_a_private_verified_file() {
        let payload = b"private fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("install").join("models");
        let mut events = Vec::new();
        let path = install_verified(
            &root,
            &spec,
            &mut Cursor::new(payload.clone()),
            &AtomicBool::new(false),
            &mut |event| events.push(event),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), payload);
        assert!(is_installed_in(&root, &spec));
        assert!(!part_path(&root, &spec).exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(&root).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        assert!(matches!(
            events.first(),
            Some(DownloadProgress::Downloading { received: 0, .. })
        ));
        assert!(matches!(events.last(), Some(DownloadProgress::Installed)));
        assert!(events
            .iter()
            .any(|event| matches!(event, DownloadProgress::Verifying)));
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn http_download_installs_and_reports_progress() {
        let payload = vec![7u8; 128 * 1024];
        let spec = fixture(&payload);
        let server = Server::new(vec![ok(payload.clone())]);
        let root = scratch("http");
        let part = part_path(&root, &spec);
        let mut events = Vec::new();
        let mut progress = |event: DownloadProgress| {
            if matches!(event, DownloadProgress::Verifying) {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    assert_eq!(
                        fs::metadata(&part).unwrap().permissions().mode() & 0o777,
                        0o600,
                        "the part file is private"
                    );
                }
            }
            events.push(event);
        };
        let path = download_spec(
            &root,
            &spec,
            &server.url,
            &AtomicBool::new(false),
            &mut progress,
            &options(),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), payload);
        assert_eq!(events.last().map(|event| format!("{event:?}")), Some("Installed".to_string()));
        assert!(events
            .iter()
            .any(|event| matches!(event, DownloadProgress::Downloading { received, .. } if *received > 0)));
        server.wait();

        // A second explicit download of a verified install is a no-op that
        // never touches the network (the URL is unreachable on purpose).
        let mut again = Vec::new();
        let path = download_spec(
            &root,
            &spec,
            UNREACHABLE,
            &AtomicBool::new(false),
            &mut |event| again.push(event),
            &options(),
        )
        .unwrap();
        assert!(path.exists());
        assert!(matches!(again.as_slice(), [DownloadProgress::Installed]));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_unrelated_file_at_the_catalog_path_is_never_overwritten() {
        let payload = b"fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("unrelated");
        let path = model_path_in(&root, &spec);
        fs::write(&path, b"user data").unwrap();
        let error = download_spec(
            &root,
            &spec,
            UNREACHABLE,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("remove it"), "{error}");
        assert_eq!(fs::read(&path).unwrap(), b"user data".to_vec());
        assert!(!part_path(&root, &spec).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_catalog_path_is_never_overwritten() {
        let payload = b"fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("symlink-final");
        let target = root.join("elsewhere.bin");
        fs::write(&target, b"target data").unwrap();
        let path = model_path_in(&root, &spec);
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(download_spec(
            &root,
            &spec,
            UNREACHABLE,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .is_err());
        assert!(fs::symlink_metadata(&path).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"target data".to_vec());
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_part_file_is_never_deleted_or_followed() {
        let payload = b"fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("symlink-part");
        let target = root.join("target.bin");
        fs::write(&target, b"keep me").unwrap();
        let part = part_path(&root, &spec);
        std::os::unix::fs::symlink(&target, &part).unwrap();
        let error = download_spec(
            &root,
            &spec,
            UNREACHABLE,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("not a regular file"), "{error}");
        assert!(fs::symlink_metadata(&part).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&target).unwrap(), b"keep me".to_vec());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_stale_owned_part_is_cleaned_on_the_next_download() {
        let payload = b"fresh fixture".to_vec();
        let spec = fixture(&payload);
        let server = Server::new(vec![ok(payload.clone())]);
        let root = scratch("stale-part");
        let part = part_path(&root, &spec);
        fs::write(&part, b"left by a killed process").unwrap();
        let path = download_spec(
            &root,
            &spec,
            &server.url,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), payload);
        assert!(!part.exists());
        server.wait();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_digest_mismatch_keeps_the_old_install_and_cleans_the_part() {
        let payload = b"stable install".to_vec();
        let spec = fixture(&payload);
        let root = scratch("digest");
        let path = model_path_in(&root, &spec);
        fs::write(&path, &payload).unwrap();
        let mut corrupt = payload.clone();
        corrupt[0] ^= 0xFF;
        let error = install_verified(
            &root,
            &spec,
            &mut Cursor::new(corrupt),
            &AtomicBool::new(false),
            &mut |_| {},
            Duration::from_secs(5),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("SHA-256"), "{error}");
        verify_managed(&spec, &path).unwrap();
        assert!(!part_path(&root, &spec).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn short_and_overlong_sources_are_rejected() {
        let payload = b"exact fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("size");

        let short = payload[..payload.len() - 1].to_vec();
        let error = install_verified(
            &root,
            &spec,
            &mut Cursor::new(short),
            &AtomicBool::new(false),
            &mut |_| {},
            Duration::from_secs(5),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("ended after"), "{error}");
        assert!(!part_path(&root, &spec).exists());

        let mut long = payload.clone();
        long.push(0);
        let error = install_verified(
            &root,
            &spec,
            &mut Cursor::new(long),
            &AtomicBool::new(false),
            &mut |_| {},
            Duration::from_secs(5),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("more than"), "{error}");
        assert!(!part_path(&root, &spec).exists());
        assert!(!model_path_in(&root, &spec).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cancel_during_transfer_cleans_up() {
        let payload = vec![9u8; 128 * 1024];
        let spec = fixture(&payload);
        let server = Server::new(vec![ok(payload)]);
        let root = scratch("cancel");
        let cancel = AtomicBool::new(false);
        let mut events = Vec::new();
        let result = download_spec(
            &root,
            &spec,
            &server.url,
            &cancel,
            &mut |event| {
                let during_transfer = matches!(
                    &event,
                    DownloadProgress::Downloading { received, .. } if *received > 0
                );
                if during_transfer {
                    cancel.store(true, Ordering::SeqCst);
                }
                events.push(event);
            },
            &options(),
        );
        assert!(result.is_err());
        assert!(matches!(events.last(), Some(DownloadProgress::Cancelled)));
        assert!(!part_path(&root, &spec).exists());
        assert!(!model_path_in(&root, &spec).exists());
        server.wait();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cancel_before_start_writes_nothing() {
        let spec = fixture(b"fixture");
        let root = scratch("cancel-start").join("models");
        let cancel = AtomicBool::new(true);
        let mut events = Vec::new();
        assert!(download_spec(
            &root,
            &spec,
            UNREACHABLE,
            &cancel,
            &mut |event| events.push(event),
            &options(),
        )
        .is_err());
        assert!(matches!(events.as_slice(), [DownloadProgress::Cancelled]));
        assert!(!root.exists());
        let _ = fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn cancel_after_hash_keeps_the_old_install() {
        let payload = b"same bytes".to_vec();
        let spec = fixture(&payload);
        let root = scratch("cancel-publish");
        let path = model_path_in(&root, &spec);
        fs::write(&path, &payload).unwrap();
        let before = fs::metadata(&path).unwrap();

        let cancel = AtomicBool::new(false);
        let error = install_verified(
            &root,
            &spec,
            &mut Cursor::new(payload.clone()),
            &cancel,
            &mut |event| {
                if matches!(event, DownloadProgress::Verifying) {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
            Duration::from_secs(5),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("cancelled"), "{error}");
        let after = fs::metadata(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(before.ino(), after.ino(), "the old install was not replaced");
        }
        assert_eq!(fs::read(&path).unwrap(), payload);
        assert!(!part_path(&root, &spec).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_read_timeout_bounds_a_stalled_server() {
        let spec = fixture(&vec![0u8; 100]);
        let server = Server::new(vec![stalled()]);
        let root = scratch("stall");
        let mut options = options();
        options.read_timeout = Duration::from_millis(100);
        let started = Instant::now();
        let result = download_spec(
            &root,
            &spec,
            &server.url,
            &AtomicBool::new(false),
            &mut |_| {},
            &options,
        );
        assert!(result.is_err());
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(!part_path(&root, &spec).exists());
        server.wait();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_total_timeout_bounds_an_endless_source() {
        struct Endless;
        impl Read for Endless {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                buffer[0] = 0;
                Ok(1)
            }
        }

        let mut spec = fixture(b"x");
        spec.bytes = u64::MAX;
        let root = scratch("endless");
        let error = install_verified(
            &root,
            &spec,
            &mut Endless,
            &AtomicBool::new(false),
            &mut |_| {},
            Duration::from_millis(50),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("timed out"), "{error}");
        assert!(!part_path(&root, &spec).exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn concurrent_downloads_are_serialized_by_the_model_lock() {
        let payload = b"concurrent fixture".to_vec();
        let spec = fixture(&payload);
        let (started_tx, started_rx) = mpsc::channel();
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let server = Server::new(vec![gated(
            payload.clone(),
            started_tx,
            Arc::clone(&release),
        )]);

        let root_a = scratch("concurrent");
        let root_b = root_a.clone();
        let url = server.url.clone();
        let download = std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            let mut ignore = |_event: DownloadProgress| {};
            download_spec(&root_a, &spec, &url, &cancel, &mut ignore, &options())
        });

        started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the first download reaches the server");
        let mut ignore = |_event: DownloadProgress| {};
        let busy = download_spec(
            &root_b,
            &spec,
            UNREACHABLE,
            &AtomicBool::new(false),
            &mut ignore,
            &options(),
        )
        .unwrap_err()
        .to_string();
        assert!(busy.contains("another rally process"), "{busy}");

        let (lock, condvar) = &*release;
        *lock.lock().unwrap() = true;
        condvar.notify_all();

        download.join().unwrap().unwrap();
        server.wait();
        assert!(is_installed_in(&root_b, &spec));
        let _ = fs::remove_dir_all(root_b);
    }

    #[test]
    fn remove_waits_for_an_active_download_and_keeps_neighbours() {
        let payload = b"remove fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("remove-during");
        let neighbour = root.join("someone-else.bin");
        fs::write(&neighbour, b"not ours").unwrap();

        let (started_tx, started_rx) = mpsc::channel();
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let server = Server::new(vec![gated(
            payload.clone(),
            started_tx,
            Arc::clone(&release),
        )]);
        let root_a = root.clone();
        let url = server.url.clone();
        let download = std::thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            let mut ignore = |_event: DownloadProgress| {};
            download_spec(&root_a, &spec, &url, &cancel, &mut ignore, &options())
        });

        started_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the download reaches the server");
        let busy = remove_in(&root, &spec).unwrap_err().to_string();
        assert!(busy.contains("another rally process"), "{busy}");

        let (lock, condvar) = &*release;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
        download.join().unwrap().unwrap();
        server.wait();

        remove_in(&root, &spec).unwrap();
        assert!(!model_path_in(&root, &spec).exists());
        assert_eq!(fs::read(&neighbour).unwrap(), b"not ours".to_vec());
        remove_in(&root, &spec).unwrap(); // idempotent
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn remove_deletes_only_its_own_files() {
        let payload = b"remove fixture".to_vec();
        let spec = fixture(&payload);
        let other = ModelSpec {
            id: "other",
            filename: "ggml-other.bin",
            ..spec
        };
        let root = scratch("remove");
        fs::write(model_path_in(&root, &spec), &payload).unwrap();
        fs::write(model_path_in(&root, &other), b"other model").unwrap();
        fs::write(part_path(&root, &spec), b"partial").unwrap();
        fs::write(root.join("config.json"), b"{}").unwrap();

        remove_in(&root, &spec).unwrap();
        assert!(!model_path_in(&root, &spec).exists());
        assert!(!part_path(&root, &spec).exists());
        assert_eq!(fs::read(model_path_in(&root, &other)).unwrap(), b"other model".to_vec());
        assert_eq!(fs::read(root.join("config.json")).unwrap(), b"{}".to_vec());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn http_errors_do_not_leak_the_query_string() {
        let spec = fixture(b"fixture");
        let server = Server::new(vec![status("500 Internal Server Error")]);
        let root = scratch("http-error");
        let url = format!("{}?token=secret", server.url);
        let error = download_spec(
            &root,
            &spec,
            &url,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("HTTP 500"), "{error}");
        assert!(!error.contains("secret"), "{error}");
        assert!(!error.contains("token"), "{error}");
        server.wait();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn https_only_redirects_are_followed_in_tests_but_downgrades_are_refused() {
        let payload = b"redirected fixture".to_vec();
        let spec = fixture(&payload);
        let root = scratch("redirect");

        // In tests plain HTTP is allowed, so a same-origin redirect works.
        let server = Server::new(vec![
            redirect(format!("/real.bin?sig=secret")),
            ok(payload.clone()),
        ]);
        let path = download_spec(
            &root,
            &spec,
            &server.url,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .unwrap();
        assert_eq!(fs::read(&path).unwrap(), payload);
        server.wait();
        fs::remove_file(&path).unwrap();

        // Without the test escape hatch the redirect policy refuses HTTP.
        let server = Server::new(vec![redirect("/next.bin".to_string())]);
        let mut strict = options();
        strict.allow_http = false;
        let error = download_spec(
            &root,
            &spec,
            &server.url,
            &AtomicBool::new(false),
            &mut |_| {},
            &strict,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("HTTP 302"), "{error}");
        assert!(!error.contains("sig="), "{error}");
        server.wait();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn an_announced_size_mismatch_is_refused_before_writing() {
        let spec = fixture(b"fixture");
        let server = Server::new(vec![announced(999)]);
        let root = scratch("announced");
        let error = download_spec(
            &root,
            &spec,
            &server.url,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("announced"), "{error}");
        assert!(!part_path(&root, &spec).exists());
        server.wait();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn close_delimited_bodies_are_checked_against_the_pinned_size() {
        let spec = fixture(b"exact fixture bytes");
        let root = scratch("close-delimited");

        let server = Server::new(vec![close_delimited(b"short".to_vec())]);
        let error = download_spec(
            &root,
            &spec,
            &server.url,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("ended after"), "{error}");
        server.wait();

        let server = Server::new(vec![close_delimited(vec![1u8; 1024])]);
        let error = download_spec(
            &root,
            &spec,
            &server.url,
            &AtomicBool::new(false),
            &mut |_| {},
            &options(),
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("more than"), "{error}");
        server.wait();

        assert!(!part_path(&root, &spec).exists());
        assert!(!model_path_in(&root, &spec).exists());
        let _ = fs::remove_dir_all(root);
    }
}
