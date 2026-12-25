//! Voice settings and the speech-model chooser (`/voice`).
//!
//! `/voice` is the independent voice picker: it configures dictation (language,
//! delivery, silence, threads, backend) and manages the native speech models
//! from [`rally_voice::models`]. It is not the LLM model picker and never
//! changes a provider, account or chat model.
//!
//! Every blocking model operation (a status check that may hash a file, a
//! download, a removal) runs on a background thread and reports over a bounded
//! channel polled from [`App::tick`]. Drawing and input never wait on it, and
//! closing the picker cancels the job so a download cannot outlive its dialog.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};

use serde_json::json;

use rally_voice::Config as VoiceConfig;
use rally_voice::models::{DownloadProgress, ModelSpec};

use super::{App, Toast};
use crate::ui::dialog::{Action, Body, Dialog, Opt, Select, Size};

/// Bytes as the chooser shows them (decimal MB, the unit the catalog sizes read in).
fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

/// `received / total` as a percentage; `…` until a total is known.
fn percent(received: u64, total: u64) -> String {
    if total == 0 { "…".to_string() } else { format!("{}%", received.saturating_mul(100) / total) }
}

/// The next value in `values` after `current` (wrapping), for a menu cycled with left/right.
fn cycle<T: Copy + PartialEq>(values: &[T], current: T, dir: i64) -> T {
    let index = values.iter().position(|value| *value == current).unwrap_or(0) as i64;
    let len = values.len() as i64;
    values[(((index + dir) % len + len) % len) as usize]
}

// ---- model state -----------------------------------------------------------

/// One model's state as the chooser shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum ModelState {
    /// The background check has not reported yet.
    #[default]
    Checking,
    /// Not on disk.
    Available,
    /// On disk and verified against the pinned checksum.
    Installed,
    /// A download is running: bytes received of the pinned total.
    Downloading { received: u64, total: u64 },
    /// The downloaded file is being hashed before it is installed.
    Verifying,
    /// The check, download or removal failed; the message says why.
    Failed(String),
}

impl ModelState {
    /// The short state shown at the right of the model row.
    pub fn label(&self) -> String {
        match self {
            ModelState::Checking => "checking…".into(),
            ModelState::Available => "available".into(),
            ModelState::Installed => "installed".into(),
            ModelState::Downloading { received, total } => {
                if *total == 0 {
                    "downloading…".into()
                } else {
                    format!("downloading {} · {}/{}", percent(*received, *total), megabytes(*received), megabytes(*total))
                }
            }
            ModelState::Verifying => "verifying…".into(),
            ModelState::Failed(_) => "failed · enter to retry".into(),
        }
    }
}

fn state_from_progress(progress: DownloadProgress) -> ModelState {
    match progress {
        DownloadProgress::Downloading { received, total } => ModelState::Downloading { received, total },
        DownloadProgress::Verifying => ModelState::Verifying,
        DownloadProgress::Installed => ModelState::Installed,
        DownloadProgress::Cancelled => ModelState::Available,
    }
}

// ---- model operations ------------------------------------------------------

/// The blocking model operations the chooser needs.
///
/// The real implementation is [`rally_voice::models`]; tests inject a fake so
/// no model file, hash or network is ever touched by the UI tests.
pub trait ModelOps: Send + Sync {
    fn catalog(&self) -> &'static [ModelSpec];
    /// Read one model's state. May hash the whole file, so it only runs on a
    /// background thread.
    fn status(&self, id: &str) -> ModelState;
    /// Download and install one model. Blocks, may use the network, and checks
    /// `cancel`; progress is reported from this thread.
    fn download(&self, id: &str, cancel: &AtomicBool, progress: &mut dyn FnMut(DownloadProgress)) -> anyhow::Result<PathBuf>;
    /// Remove one installed model. Idempotent when it is absent.
    fn remove(&self, id: &str) -> anyhow::Result<()>;
}

/// The real operations: [`rally_voice::models`].
struct RallyModels;

impl ModelOps for RallyModels {
    fn catalog(&self) -> &'static [ModelSpec] {
        rally_voice::models::catalog()
    }

    fn status(&self, id: &str) -> ModelState {
        // `model_path` is a pure path and a stat is cheap: only a file that is
        // actually there gets hashed by `verify` (never on the UI thread).
        match rally_voice::models::model_path(id) {
            Err(error) => ModelState::Failed(format!("{error}")),
            Ok(path) if !path.exists() => ModelState::Available,
            Ok(_) => match rally_voice::models::verify(id) {
                Ok(_) => ModelState::Installed,
                Err(error) => ModelState::Failed(format!("{error}")),
            },
        }
    }

    fn download(&self, id: &str, cancel: &AtomicBool, progress: &mut dyn FnMut(DownloadProgress)) -> anyhow::Result<PathBuf> {
        rally_voice::models::download(id, cancel, |update| progress(update))
    }

    fn remove(&self, id: &str) -> anyhow::Result<()> {
        rally_voice::models::remove(id)
    }
}

// ---- background job --------------------------------------------------------

/// `/voice` state that outlives one dialog: the last model states and the
/// background job (check, download or removal), if one is running.
pub struct VoiceSettings {
    /// The blocking model operations. Tests replace this with a fake.
    ops: Arc<dyn ModelOps>,
    /// Model states by catalog id, kept across dialog openings.
    pub models: HashMap<String, ModelState>,
    /// Whether a full catalog check has reported at least once.
    pub probed: bool,
    /// The job in flight, if any.
    job: Option<Job>,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        VoiceSettings { ops: Arc::new(RallyModels), models: HashMap::new(), probed: false, job: None }
    }
}

impl VoiceSettings {
    /// Whether a background voice-model job is running (drives the animation tick).
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }
}

/// What a background job is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JobKind {
    Probe,
    Download,
    Remove,
}

/// A background voice-model job: its cancel flag and the bounded channel it
/// reports on.
struct Job {
    kind: JobKind,
    cancel: Arc<AtomicBool>,
    rx: Receiver<JobMsg>,
}

impl Drop for Job {
    /// Dropping the job (picker closed, app quitting) asks the worker to stop;
    /// a download that sees the flag cleans up its partial file.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

/// One report from a background job. Progress is coalesced by the receiver.
enum JobMsg {
    State { model: String, state: ModelState },
    Progress { model: String, progress: DownloadProgress },
    Done { model: String, result: Result<(), String> },
    ProbeDone,
}

// ---- the dialog ------------------------------------------------------------

impl App {
    /// `/voice`: open the independent voice settings and model chooser.
    pub(super) fn open_voice_settings(&mut self) {
        // A job cannot outlive the picker it reports to.
        self.voice_settings_closed();
        let select = self.voice_select();
        self.open_dialog(Dialog::select("voice", select, Size::Medium));
        self.probe_voice_models();
    }

    /// The voice dialog's option list, rebuilt from the live config and states.
    fn voice_select(&self) -> Select {
        // A bad `voice` block is named in the footer instead of silently falling
        // back to defaults for the rows: the chooser still opens so it can be fixed.
        let (config, config_error) = match VoiceConfig::try_from_value(Some(&self.config.raw)) {
            Ok(config) => (config, None),
            Err(error) => (VoiceConfig::from_value(Some(&self.config.raw)), Some(format!("voice configuration: {error}"))),
        };
        let mut options: Vec<Opt> = Vec::new();
        let mut current = None;
        for spec in self.voice.settings.ops.catalog() {
            let state = self.voice.settings.models.get(spec.id).cloned().unwrap_or_default();
            let selected = config.model == spec.id;
            if selected {
                current = Some(format!("model:{}", spec.id));
            }
            let mut option = Opt::new(spec.name, format!("model:{}", spec.id))
                .cat("Model")
                .desc(spec.filename)
                .foot(model_footer(&state, selected));
            // Kept short enough for the Medium dialog's detail width (48 cells): the
            // RAM unit must survive, and "est." marks the upstream figure as an
            // estimate (README explains it is upstream, not measured here).
            option.details = vec![format!("{} weights · ~{} MB RAM (est.)", megabytes(spec.bytes), spec.estimated_ram_mb)];
            if let ModelState::Failed(error) = &state {
                option.details.push(format!("last error: {error}"));
            }
            options.push(option);
        }

        let mut dictation = Opt::new("Dictation", "setting:enabled")
            .cat("Settings")
            .foot(if config.enabled { "on (default)" } else { "off" });
        dictation.details = vec![
            "On by default: the mic key needs no enable flag. A speech model is downloaded only after you confirm its size and RAM here, or with `rally voice download <model>`.".into(),
        ];
        options.push(dictation);

        let mut language = Opt::new("Language", "setting:language").cat("Settings").foot(language_label(&config.language));
        if config.language == "ar" {
            language.details = vec!["Darija is transcribed as Arabic by the multilingual model; quality is unvalidated.".into()];
        }
        options.push(language);

        let mut delivery = Opt::new("Delivery", "setting:delivery").cat("Settings").foot(if config.auto_send { "hands-free" } else { "review" });
        if config.auto_send {
            delivery.details = vec!["Submits the transcript when the prompt is active and focused.".into()];
        }
        options.push(delivery);

        options.push(Opt::new("Silence", "setting:silence").cat("Settings").foot(silence_label(config.silence_ms)));
        options.push(
            Opt::new("Threads", "setting:threads")
                .cat("Settings")
                .foot(if self.config.get("voice.threads").is_some() { format!("{}", config.threads) } else { format!("{} (default)", config.threads) }),
        );

        let native = rally_voice::native::available();
        let backend = if matches!(&config.backend, rally_voice::Backend::Python) {
            "python (compatibility)".to_string()
        } else if native {
            "native".to_string()
        } else {
            "native (unavailable)".to_string()
        };
        let mut backend_option = Opt::new("Backend", "setting:backend").cat("Settings").foot(backend);
        if matches!(&config.backend, rally_voice::Backend::Native) && !native {
            backend_option.details = vec!["Native speech-to-text is not available in this build; Python is compatibility only.".into()];
        }
        options.push(backend_option);

        let mut select = Select::new("Voice settings", options);
        select.current = current;
        select.hints = vec![("change".into(), "←/→".into())];
        select.actions = vec![Action::key("left"), Action::key("right")];
        let note = config_error.or_else(|| {
            if matches!(&config.backend, rally_voice::Backend::Native) && !native {
                Some("Native speech-to-text is unavailable in this build".to_string())
            } else if !self.voice.settings.ops.catalog().iter().any(|spec| spec.id == config.model.as_str()) {
                Some(format!("voice.model \"{}\" is not a native model", config.model))
            } else {
                None
            }
        });
        if let Some(text) = note {
            select.footer_text = Some((text, self.theme().text.muted));
        }
        select
    }

    /// Check every catalog model in the background: `is_installed`/`verify` may
    /// hash a whole file, so they never run on the UI thread.
    fn probe_voice_models(&mut self) {
        let ops = Arc::clone(&self.voice.settings.ops);
        let ids: Vec<&'static str> = ops.catalog().iter().map(|spec| spec.id).collect();
        self.voice.settings.probed = false;
        if ids.is_empty() {
            self.voice.settings.probed = true;
            return;
        }
        self.start_job(JobKind::Probe, move |tx, cancel| {
            for id in ids {
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                let state = ops.status(id);
                if tx.send(JobMsg::State { model: id.to_string(), state }).is_err() {
                    return;
                }
            }
            let _ = tx.send(JobMsg::ProbeDone);
        });
    }

    /// Start a job on its own thread with a bounded report channel.
    fn start_job(&mut self, kind: JobKind, worker: impl FnOnce(SyncSender<JobMsg>, Arc<AtomicBool>) + Send + 'static) -> bool {
        if self.voice.settings.job.is_some() {
            self.info("A voice model task is already running");
            return false;
        }
        let (tx, rx) = mpsc::sync_channel(16);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        match std::thread::Builder::new().name("rally-voice-models".into()).spawn(move || worker(tx, worker_cancel)) {
            Ok(_) => {
                self.voice.settings.job = Some(Job { kind, cancel, rx });
                true
            }
            Err(error) => {
                self.toast(Toast::new("error", format!("Could not start the voice model task: {error}")));
                false
            }
        }
    }

    fn start_voice_download(&mut self, id: String) {
        let ops = Arc::clone(&self.voice.settings.ops);
        let model = id.clone();
        let started = self.start_job(JobKind::Download, move |tx, cancel| {
            let progress_tx = tx.clone();
            let progress_model = model.clone();
            let mut progress = move |update: DownloadProgress| {
                // Bounded: a full channel drops this update; the next one carries the
                // newest state and the final `Done` is sent separately.
                let _ = progress_tx.try_send(JobMsg::Progress { model: progress_model.clone(), progress: update });
            };
            let result = ops.download(&model, &cancel, &mut progress).map(|_| ()).map_err(|error| format!("{error}"));
            let _ = tx.send(JobMsg::Done { model, result });
        });
        if started {
            self.voice.settings.models.insert(id, ModelState::Downloading { received: 0, total: 0 });
            self.rebuild_voice_dialog();
        }
    }

    fn start_voice_remove(&mut self, id: String) {
        let ops = Arc::clone(&self.voice.settings.ops);
        let model = id.clone();
        if self.start_job(JobKind::Remove, move |tx, _cancel| {
            let result = ops.remove(&model).map_err(|error| format!("{error}"));
            let _ = tx.send(JobMsg::Done { model, result });
        }) {
            self.rebuild_voice_dialog();
        }
    }

    /// Cancel the running job and drop it: called when the picker closes.
    pub(super) fn voice_settings_closed(&mut self) {
        if let Some(job) = self.voice.settings.job.take() {
            job.cancel.store(true, Ordering::SeqCst);
            // A cancelled download installs nothing: its rows go back to
            // available instead of staying frozen at "downloading…".
            for state in self.voice.settings.models.values_mut() {
                if matches!(state, ModelState::Downloading { .. } | ModelState::Verifying) {
                    *state = ModelState::Available;
                }
            }
        }
    }

    /// Drain the background job into the UI. Called from [`App::tick`], bounded:
    /// at most 64 messages per tick, and progress is coalesced per model to its
    /// latest value, so a fast download can never queue an unbounded backlog.
    pub(super) fn poll_voice_settings(&mut self) {
        const MAX_MESSAGES: usize = 64;
        if self.voice.settings.job.is_some() && !self.dialogs.iter().any(|dialog| dialog.purpose == "voice") {
            // Every close path (escape, another dialog replacing it, app cleanup)
            // lands here, so no download outlives its picker.
            self.voice_settings_closed();
            return;
        }
        let Some(job) = &self.voice.settings.job else { return };
        let kind = job.kind;
        let cancelled = job.cancel.load(Ordering::SeqCst);
        let mut states: Vec<(String, ModelState)> = Vec::new();
        let mut progress: HashMap<String, DownloadProgress> = HashMap::new();
        let mut done: Vec<(String, Result<(), String>)> = Vec::new();
        let mut probe_done = false;
        let mut terminal = false;
        let mut unreported = false;
        for _ in 0..MAX_MESSAGES {
            match job.rx.try_recv() {
                Ok(JobMsg::State { model, state }) => states.push((model, state)),
                Ok(JobMsg::Progress { model, progress: update }) => {
                    progress.insert(model, update);
                }
                Ok(JobMsg::Done { model, result }) => {
                    done.push((model, result));
                    terminal = true;
                    // A terminal report is the worker's last message: the sender
                    // dropping right after it is the normal end of the channel,
                    // not a lost worker (stopping here keeps `unreported` false).
                    break;
                }
                Ok(JobMsg::ProbeDone) => {
                    probe_done = true;
                    terminal = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // The worker ended without its terminal report (a panic).
                    terminal = true;
                    unreported = true;
                    break;
                }
            }
        }
        let empty = states.is_empty() && progress.is_empty() && done.is_empty() && !probe_done && !unreported;
        for (model, state) in states {
            self.voice.settings.models.insert(model, state);
        }
        for (model, update) in progress {
            self.voice.settings.models.insert(model, state_from_progress(update));
        }
        for (model, result) in done {
            match (kind, result) {
                (JobKind::Remove, Ok(())) => {
                    self.voice.settings.models.insert(model.clone(), ModelState::Available);
                    self.toast(Toast::new("info", format!("Voice model {model} removed")));
                }
                (JobKind::Remove, Err(error)) => {
                    // The file is still there: keep it selectable and say what failed.
                    self.voice.settings.models.insert(model.clone(), ModelState::Installed);
                    self.toast(Toast::new("error", format!("Could not remove voice model {model}: {error}")));
                }
                (_, Ok(())) => {
                    self.voice.settings.models.insert(model.clone(), ModelState::Installed);
                    self.toast(Toast::new("info", format!("Voice model {model} installed")));
                }
                (_, Err(_)) if cancelled => {
                    self.voice.settings.models.insert(model, ModelState::Available);
                    self.info("Voice model download cancelled");
                }
                (_, Err(error)) => {
                    self.voice.settings.models.insert(model.clone(), ModelState::Failed(error.clone()));
                    self.toast(Toast::new("error", format!("Voice model {model}: {error}")));
                }
            }
        }
        if probe_done {
            self.voice.settings.probed = true;
        }
        if unreported {
            // No terminal message: never leave a spinner or a half state behind.
            for state in self.voice.settings.models.values_mut() {
                if matches!(state, ModelState::Downloading { .. } | ModelState::Verifying) {
                    *state = ModelState::Available;
                }
            }
            self.info("The voice model task stopped unexpectedly");
        }
        if terminal {
            // Dropping the job sets its cancel flag; the worker has already
            // reported its terminal message and nothing is left running.
            self.voice.settings.job = None;
        }
        if !empty {
            self.rebuild_voice_dialog();
            self.dirty = true;
        }
    }

    /// Replace the open voice dialog's list, keeping its filter and selected row:
    /// background updates must not move the user's cursor.
    fn rebuild_voice_dialog(&mut self) {
        let Some(position) = self.dialogs.iter().position(|dialog| dialog.purpose == "voice") else { return };
        let (filter, selected) = match &self.dialogs[position].body {
            Body::Select(select) => (select.filter.clone(), select.selected_value()),
            _ => (String::new(), None),
        };
        let mut select = self.voice_select();
        if !filter.is_empty() {
            select.set_filter(filter);
        }
        if let Some(value) = selected {
            let visible = select.visible();
            if let Some(index) = visible.iter().position(|index| select.options[*index].value == value) {
                select.selected = index;
            }
        }
        self.dialogs[position].body = Body::Select(Box::new(select));
        self.dirty = true;
    }

    // ---- dialog outcomes ---------------------------------------------------

    /// Enter on a row of the voice settings list.
    pub(super) fn voice_dialog_select(&mut self, value: &str) {
        if let Some(id) = value.strip_prefix("model:") {
            self.voice_model_enter(id);
        } else if let Some(path) = value.strip_prefix("setting:") {
            self.change_voice_setting(path, 1);
        }
    }

    /// Footer actions of the voice settings list (`left`/`right` step a setting).
    pub(super) fn voice_dialog_action(&mut self, id: &str, value: Option<String>) {
        let Some(value) = value else { return };
        match id {
            "key:left" => self.voice_dialog_step(&value, -1),
            "key:right" => self.voice_dialog_step(&value, 1),
            _ => {}
        }
    }

    fn voice_dialog_step(&mut self, value: &str, dir: i64) {
        if let Some(path) = value.strip_prefix("setting:") {
            self.change_voice_setting(path, dir);
        }
    }

    /// Enter on a model row: select an installed one, offer to download a missing
    /// one (never silently fetch), and do nothing while a check or download runs.
    fn voice_model_enter(&mut self, id: &str) {
        let state = self.voice.settings.models.get(id).cloned().unwrap_or_default();
        match state {
            ModelState::Installed | ModelState::Failed(_) => self.open_voice_model_actions(id, &state),
            ModelState::Available => self.confirm_voice_download(id),
            ModelState::Checking => self.info("Still checking the voice model…"),
            ModelState::Downloading { .. } | ModelState::Verifying => self.info("The voice model download is already running"),
        }
    }

    /// The actions of a model: use an installed one; retry or remove one whose
    /// check/download failed (a mismatched file is never overwritten, so removal
    /// is the way out of a corrupt install).
    fn open_voice_model_actions(&mut self, id: &str, state: &ModelState) {
        let Some(spec) = self.voice.settings.ops.catalog().iter().find(|spec| spec.id == id).copied() else { return };
        let selected = VoiceConfig::try_from_value(Some(&self.config.raw)).map(|config| config.model == id).unwrap_or(false);
        let options = match state {
            ModelState::Installed => vec![
                Opt::new("Use for dictation", "use").foot(if selected { "selected" } else { "" }),
                Opt::new("Remove from disk", "remove").foot(format!("frees {}", megabytes(spec.bytes))),
            ],
            _ => vec![
                Opt::new("Retry download", "download").foot(megabytes(spec.bytes)),
                Opt::new("Remove from disk", "remove").foot(format!("frees {}", megabytes(spec.bytes))),
            ],
        };
        let mut dialog = Dialog::select("voice-model", Select::new(format!("{} model", spec.name), options), Size::Medium);
        dialog.data = json!({ "model": id });
        self.dialogs.push(dialog);
        self.dirty = true;
    }

    /// Ask before downloading: the size on disk and the RAM estimate are shown,
    /// and nothing is fetched until the user confirms.
    fn confirm_voice_download(&mut self, id: &str) {
        let Some(spec) = self.voice.settings.ops.catalog().iter().find(|spec| spec.id == id).copied() else { return };
        let message = format!(
            "Download the {} speech model? The download is {} ({} bytes) and it takes about {} MB of RAM when loaded. The file is stored in Rally's data directory and checked against its pinned SHA-256 before it is installed.",
            spec.name,
            megabytes(spec.bytes),
            spec.bytes,
            spec.estimated_ram_mb
        );
        let mut dialog = Dialog::new("voice-confirm", Body::Confirm { title: format!("Download {}?", spec.name), message, confirm: false });
        dialog.data = json!({ "action": "download", "model": id });
        self.dialogs.push(dialog);
        self.dirty = true;
    }

    /// Ask before removing an installed model.
    fn confirm_voice_remove(&mut self, id: &str) {
        let Some(spec) = self.voice.settings.ops.catalog().iter().find(|spec| spec.id == id).copied() else { return };
        let message = format!(
            "Remove the {} speech model? It frees {} on disk ({} bytes); it occupies about {} MB of RAM while loaded. You can download it again from /voice.",
            spec.name,
            megabytes(spec.bytes),
            spec.bytes,
            spec.estimated_ram_mb
        );
        let mut dialog = Dialog::new("voice-confirm", Body::Confirm { title: format!("Remove {}?", spec.name), message, confirm: false });
        dialog.data = json!({ "action": "remove", "model": id });
        self.dialogs.push(dialog);
        self.dirty = true;
    }

    /// The answer to a download/removal confirmation. Only an explicit yes starts
    /// the job; the confirm dialog defaults to Cancel.
    pub(super) fn voice_confirm(&mut self, yes: bool, data: &serde_json::Value) {
        let action = data.get("action").and_then(|action| action.as_str()).unwrap_or_default().to_string();
        let model = data.get("model").and_then(|model| model.as_str()).unwrap_or_default().to_string();
        self.close_dialog();
        if !yes || model.is_empty() {
            return;
        }
        match action.as_str() {
            "download" => self.start_voice_download(model),
            "remove" => self.start_voice_remove(model),
            _ => {}
        }
    }

    /// Enter or an action on the model menu.
    pub(super) fn voice_model_dialog_select(&mut self, value: &str, data: &serde_json::Value) {
        let model = data.get("model").and_then(|model| model.as_str()).unwrap_or_default().to_string();
        self.close_dialog();
        match value {
            "use" => self.use_voice_model(&model),
            "download" => self.confirm_voice_download(&model),
            "remove" => self.confirm_voice_remove(&model),
            _ => {}
        }
    }

    /// Persist the chosen model, but only after the state check verified it.
    fn use_voice_model(&mut self, id: &str) {
        if !matches!(self.voice.settings.models.get(id), Some(ModelState::Installed)) {
            self.toast(Toast::new("warning", "That voice model is not installed and verified"));
            return;
        }
        // A managed model is native and lives in Rally's own model directory:
        // switch the backend and clear a legacy/custom `modelDir` in the same
        // write, or the next recording would keep using the external worker or
        // directory. `python`/`sourceDir` stay for anyone who switches back.
        let changes = [
            ("voice.backend", Some(json!("native"))),
            ("voice.model", Some(json!(id))),
            ("voice.modelDir", None),
        ];
        if let Err(error) = self.config.try_set_many(&changes) {
            self.toast(Toast::new("error", format!("Could not save the voice model: {error}")));
            return;
        }
        // The old worker's result must not land after the switch.
        self.cancel_voice_if_active();
        self.rebuild_voice_dialog();
        self.toast(Toast::new("info", format!("Voice model: {id}")));
    }

    /// Persist one voice setting, reporting a failed write instead of claiming it.
    fn save_voice_setting(&mut self, path: &str, value: serde_json::Value) -> bool {
        match self.config.try_set(path, Some(value)) {
            Ok(()) => true,
            Err(error) => {
                self.toast(Toast::new("error", format!("Could not save {path}: {error}")));
                false
            }
        }
    }

    /// Step one voice setting with `dir` (-1/+1) and persist it.
    pub(super) fn change_voice_setting(&mut self, path: &str, dir: i64) {
        let config = match VoiceConfig::try_from_value(Some(&self.config.raw)) {
            Ok(config) => config,
            Err(error) => {
                self.toast(Toast::new("error", format!("Fix the voice configuration first: {error}")));
                return;
            }
        };
        match path {
            "enabled" => {
                if self.save_voice_setting("voice.enabled", json!(!config.enabled)) && config.enabled {
                    // Turning dictation off stops a recording in flight; turning
                    // it on needs no worker restart (the model stays warm).
                    self.cancel_voice_if_active();
                }
            }
            "language" => {
                const LANGUAGES: [&str; 4] = ["auto", "en", "ar", "fr"];
                let next = cycle(&LANGUAGES, config.language.as_str(), dir);
                if self.save_voice_setting("voice.language", json!(next)) {
                    // The next dictation must not deliver a result from a worker still using the old language.
                    self.cancel_voice_if_active();
                }
            }
            "delivery" => {
                // `autoSend` is copied when a recording starts, so changing it here
                // cannot flip what an in-flight recording does with its transcript.
                self.save_voice_setting("voice.autoSend", json!(!config.auto_send));
            }
            "silence" => {
                // Manual finish (0), automatic end of utterance (900), or a longer pause.
                // `maxMs` stays the wall guard in every mode.
                const PRESETS: [u64; 3] = [0, 900, 1500];
                let next = cycle(&PRESETS, config.silence_ms, dir);
                self.save_voice_setting("voice.silenceMs", json!(next));
            }
            "threads" => {
                const STEPS: [u32; 7] = [1, 2, 4, 8, 16, 32, 64];
                let current = config.threads.clamp(1, 64);
                let index = STEPS.iter().rposition(|step| *step <= current).unwrap_or(0);
                let next = if dir >= 0 { STEPS[(index + 1).min(STEPS.len() - 1)] } else { STEPS[index.saturating_sub(1)] };
                // Threads are part of the worker configuration: a recording in
                // flight would keep the old worker, so cancel it after the save.
                if self.save_voice_setting("voice.threads", json!(next)) {
                    self.cancel_voice_if_active();
                }
            }
            "backend" => {
                let next = cycle(&["native", "python"], config.backend.as_str(), dir);
                // The backend decides which worker a recording uses: cancel
                // the in-flight one only once the new value is saved.
                if self.save_voice_setting("voice.backend", json!(next)) {
                    self.cancel_voice_if_active();
                }
            }
            _ => return,
        }
        self.rebuild_voice_dialog();
    }

    /// Stop a recording/transcription whose worker is about to be replaced by a
    /// new setting: the accepted id is cleared before the old result can land.
    fn cancel_voice_if_active(&mut self) {
        if self.voice.session_id.is_some() {
            self.cancel_voice();
        }
    }
}

/// The footer of a model row: its state, prefixed when it is the selected model.
fn model_footer(state: &ModelState, selected: bool) -> String {
    let state = state.label();
    if selected { format!("selected · {state}") } else { state }
}

fn language_label(language: &str) -> String {
    match language {
        "auto" => "auto-detect".into(),
        "en" => "English (en)".into(),
        "ar" => "Arabic (ar)".into(),
        "fr" => "French (fr)".into(),
        other => other.to_string(),
    }
}

fn silence_label(silence_ms: u64) -> String {
    match silence_ms {
        0 => "manual (0 ms)".into(),
        900 => "automatic (900 ms)".into(),
        value => format!("{value} ms"),
    }
}

/// The toast for a failed dictation start: the exact error, plus a way into
/// `/voice` for the native backend, whose errors name a missing model or a
/// disabled engine. The preflight runs in `rally-voice` before the microphone
/// opens, so this hint is shown before any capture.
pub(super) fn voice_start_failure(message: String, native: bool) -> Toast {
    // No model installed is the common first-run failure: the notification
    // names the install route (Settings here, or `rally voice download
    // <model>` in a terminal) instead of leaving a bare error. Nothing is
    // downloaded from this path; installing still needs explicit consent
    // with the model's size and RAM shown.
    let missing_model = message.contains("is not installed");
    let mut toast = Toast::new("error", message);
    if native {
        let label = if missing_model { "Install voice model" } else { "Voice settings" };
        toast.action = Some((label.into(), "voice.settings".into()));
    }
    toast
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::voice::Phase;
    use crate::keymap::Stroke;
    use serde_json::json;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::tests::{app, render};

    // A fake catalog: the UI never needs the real weights, hashes or URLs.
    const FAKE_CATALOG: &[ModelSpec] = &[
        ModelSpec { id: "tiny", name: "tiny", filename: "ggml-tiny.bin", bytes: 1_000_000, estimated_ram_mb: 10, sha256: "00", url: "https://example.invalid/tiny", engine: "whisper.cpp", languages: &["en", "fr", "ar"], licence: "MIT", recommended: false, speed_label: "fast", quality_label: "test", darija_note: "test" },
        ModelSpec { id: "base", name: "base", filename: "ggml-base.bin", bytes: 2_000_000, estimated_ram_mb: 20, sha256: "01", url: "https://example.invalid/base", engine: "whisper.cpp", languages: &["en", "fr", "ar"], licence: "MIT", recommended: false, speed_label: "fast", quality_label: "test", darija_note: "test" },
        ModelSpec { id: "small", name: "small", filename: "ggml-small.bin", bytes: 3_000_000, estimated_ram_mb: 30, sha256: "02", url: "https://example.invalid/small", engine: "whisper.cpp", languages: &["en", "fr", "ar"], licence: "MIT", recommended: false, speed_label: "fast", quality_label: "test", darija_note: "test" },
    ];

    /// One scripted step of a fake download.
    enum Step {
        Progress(DownloadProgress),
        /// Block until the test releases it (or the job is cancelled).
        Wait,
        Fail(String),
    }

    /// Deterministic stand-in for `rally_voice::models`: no file, hash or network.
    struct FakeModels {
        catalog: &'static [ModelSpec],
        statuses: std::sync::Mutex<HashMap<String, ModelState>>,
        scripts: std::sync::Mutex<HashMap<String, Vec<Step>>>,
        downloads: std::sync::Mutex<Vec<String>>,
        removes: std::sync::Mutex<Vec<String>>,
        remove_error: std::sync::Mutex<Option<String>>,
        released: AtomicBool,
        waiting: AtomicBool,
        cancelled: AtomicBool,
    }

    impl FakeModels {
        fn new(statuses: &[(&str, ModelState)]) -> FakeModels {
            FakeModels::with_catalog(FAKE_CATALOG, statuses)
        }

        fn with_catalog(catalog: &'static [ModelSpec], statuses: &[(&str, ModelState)]) -> FakeModels {
            FakeModels {
                catalog,
                statuses: std::sync::Mutex::new(statuses.iter().map(|(id, state)| (id.to_string(), state.clone())).collect()),
                scripts: std::sync::Mutex::new(HashMap::new()),
                downloads: std::sync::Mutex::new(Vec::new()),
                removes: std::sync::Mutex::new(Vec::new()),
                remove_error: std::sync::Mutex::new(None),
                released: AtomicBool::new(false),
                waiting: AtomicBool::new(false),
                cancelled: AtomicBool::new(false),
            }
        }

        fn script(&self, id: &str, steps: Vec<Step>) {
            self.scripts.lock().unwrap().insert(id.to_string(), steps);
        }

        fn release(&self) {
            self.released.store(true, Ordering::SeqCst);
        }

        fn downloaded(&self) -> Vec<String> {
            self.downloads.lock().unwrap().clone()
        }

        fn removed(&self) -> Vec<String> {
            self.removes.lock().unwrap().clone()
        }
    }

    impl ModelOps for FakeModels {
        fn catalog(&self) -> &'static [ModelSpec] {
            self.catalog
        }

        fn status(&self, id: &str) -> ModelState {
            self.statuses.lock().unwrap().get(id).cloned().unwrap_or(ModelState::Available)
        }

        fn download(&self, id: &str, cancel: &AtomicBool, progress: &mut dyn FnMut(DownloadProgress)) -> anyhow::Result<PathBuf> {
            self.downloads.lock().unwrap().push(id.to_string());
            let steps = self.scripts.lock().unwrap().remove(id).unwrap_or_default();
            for step in steps {
                match step {
                    Step::Progress(update) => progress(update),
                    Step::Wait => {
                        self.waiting.store(true, Ordering::SeqCst);
                        loop {
                            if cancel.load(Ordering::SeqCst) {
                                self.cancelled.store(true, Ordering::SeqCst);
                                progress(DownloadProgress::Cancelled);
                                anyhow::bail!("cancelled");
                            }
                            if self.released.swap(false, Ordering::SeqCst) {
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                        self.waiting.store(false, Ordering::SeqCst);
                    }
                    Step::Fail(error) => anyhow::bail!("{error}"),
                }
            }
            Ok(PathBuf::from("/fake/voice/models").join(id))
        }

        fn remove(&self, id: &str) -> anyhow::Result<()> {
            self.removes.lock().unwrap().push(id.to_string());
            if let Some(error) = self.remove_error.lock().unwrap().take() {
                anyhow::bail!("{error}");
            }
            self.statuses.lock().unwrap().insert(id.to_string(), ModelState::Available);
            Ok(())
        }
    }

    fn voice_app(fake: Arc<FakeModels>) -> App {
        let mut a = app();
        let ops: Arc<dyn ModelOps> = fake;
        a.voice.settings.ops = ops;
        a
    }

    /// Tick until `done`, with a real deadline so a bug fails instead of hanging.
    fn wait_for(a: &mut App, what: &str, mut done: impl FnMut(&App) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done(a) {
            assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
            a.tick();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// Open `/voice` and wait for the background model check.
    fn open(a: &mut App) {
        a.run_command("voice.settings", None);
        wait_for(a, "the model check", |a| a.voice.settings.probed);
    }

    #[test]
    fn voice_picker_is_independent_of_the_llm_model() {
        let fake = Arc::new(FakeModels::new(&[("base", ModelState::Installed)]));
        let mut a = voice_app(fake);
        let llm = a.current_model();
        open(&mut a);
        let dialog = a.dialogs.last().expect("the voice dialog is open");
        assert_eq!(dialog.purpose, "voice");
        let select = match &dialog.body {
            Body::Select(select) => select,
            _ => panic!("expected a select"),
        };
        assert!(select.options.iter().any(|option| option.value == "model:base"));
        assert!(!select.options.iter().any(|option| option.title.contains("Claude") || option.value.contains("anthropic")));
        // The installed model is focused; use it.
        a.on_key(Stroke::key("return"));
        assert_eq!(a.dialogs.last().unwrap().purpose, "voice-model");
        a.on_key(Stroke::key("return"));
        assert_eq!(a.config.str("voice.model"), Some("base"));
        assert_eq!(a.current_model(), llm, "the LLM model is untouched");
        assert!(a.editor.is_empty());
    }

    #[test]
    fn confirmation_is_required_before_a_download() {
        let fake = Arc::new(FakeModels::new(&[]));
        let mut a = voice_app(fake.clone());
        open(&mut a);
        a.on_key(Stroke::key("return"));
        assert_eq!(a.dialogs.last().unwrap().purpose, "voice-confirm");
        assert!(fake.downloaded().is_empty(), "nothing is fetched before confirmation");
        // Escape backs out without starting anything.
        a.on_key(Stroke::key("escape"));
        assert_eq!(a.dialogs.last().unwrap().purpose, "voice");
        assert!(fake.downloaded().is_empty());
        assert!(!a.voice.settings.busy());
        // The confirmation defaults to Cancel: enter alone starts nothing.
        a.on_key(Stroke::key("return"));
        a.on_key(Stroke::key("return"));
        assert!(fake.downloaded().is_empty(), "the default answer is Cancel");
        assert_eq!(a.dialogs.last().unwrap().purpose, "voice");
    }

    #[test]
    fn download_progress_is_shown_and_the_ui_stays_responsive() {
        let fake = Arc::new(FakeModels::new(&[]));
        fake.script(
            "base",
            vec![
                Step::Progress(DownloadProgress::Downloading { received: 1_000_000, total: 2_000_000 }),
                Step::Wait,
                Step::Progress(DownloadProgress::Verifying),
                Step::Wait,
                Step::Progress(DownloadProgress::Installed),
            ],
        );
        let mut a = voice_app(fake.clone());
        open(&mut a);
        a.on_key(Stroke::key("return"));
        a.on_key(Stroke::key("right"));
        a.on_key(Stroke::key("return"));
        wait_for(&mut a, "the download progress", |a| {
            matches!(a.voice.settings.models.get("base"), Some(ModelState::Downloading { received: 1_000_000, total: 2_000_000 }))
        });
        let joined = render(&mut a, 80, 24).join("\n");
        assert!(joined.contains("downloading 50%"), "{joined}");
        // The worker is blocked in Wait: the list still moves and updates.
        a.on_key(Stroke::key("down"));
        assert_eq!(a.dialogs.last_mut().unwrap().sel().unwrap().selected_value().as_deref(), Some("model:small"));
        fake.release();
        wait_for(&mut a, "the verification", |a| matches!(a.voice.settings.models.get("base"), Some(ModelState::Verifying)));
        assert!(render(&mut a, 80, 24).join("\n").contains("verifying"), "the verification state is rendered");
        fake.release();
        wait_for(&mut a, "the install", |a| matches!(a.voice.settings.models.get("base"), Some(ModelState::Installed)));
        wait_for(&mut a, "the job to end", |a| !a.voice.settings.busy());
        assert!(a.toast.as_ref().is_some_and(|toast| toast.message.contains("installed")), "{:?}", a.toast);
    }

    #[test]
    fn download_failure_is_visible_and_retry_works() {
        let fake = Arc::new(FakeModels::new(&[]));
        fake.script("base", vec![Step::Fail("disk full".into())]);
        let mut a = voice_app(fake.clone());
        open(&mut a);
        a.on_key(Stroke::key("return"));
        a.on_key(Stroke::key("right"));
        a.on_key(Stroke::key("return"));
        wait_for(&mut a, "the failure", |a| matches!(a.voice.settings.models.get("base"), Some(ModelState::Failed(_))));
        wait_for(&mut a, "the job to end", |a| !a.voice.settings.busy());
        assert!(a.toast.as_ref().is_some_and(|toast| toast.message.contains("disk full")), "{:?}", a.toast);
        // The failed row offers a retry (and removing the broken file).
        fake.script("base", vec![Step::Progress(DownloadProgress::Installed)]);
        a.on_key(Stroke::key("return")); // actions: Retry download / Remove from disk
        a.on_key(Stroke::key("return")); // Retry download
        a.on_key(Stroke::key("right")); // Confirm
        a.on_key(Stroke::key("return")); // start
        wait_for(&mut a, "the retry", |a| matches!(a.voice.settings.models.get("base"), Some(ModelState::Installed)));
        wait_for(&mut a, "the job to end", |a| !a.voice.settings.busy());
    }

    /// A voice dialog with no background probe, so a hand-made job can drive
    /// `poll_voice_settings` directly.
    fn dialog_app() -> App {
        let mut a = app();
        a.open_dialog(Dialog::select("voice", Select::new("Voice settings", Vec::new()), Size::Medium));
        a
    }

    #[test]
    fn a_done_followed_by_sender_drop_is_not_a_failure() {
        let mut a = dialog_app();
        a.voice.settings.models.insert("base".into(), ModelState::Downloading { received: 1, total: 2 });
        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        tx.send(JobMsg::Done { model: "base".into(), result: Ok(()) }).unwrap();
        // The worker ends right after its terminal report: this EOF is normal.
        drop(tx);
        a.voice.settings.job = Some(Job { kind: JobKind::Download, cancel: Arc::new(AtomicBool::new(false)), rx });
        a.poll_voice_settings();
        assert!(matches!(a.voice.settings.models.get("base"), Some(ModelState::Installed)));
        assert!(a.toast.as_ref().is_some_and(|toast| toast.message.contains("installed")), "{:?}", a.toast);
        assert!(!a.toast.as_ref().is_some_and(|toast| toast.message.contains("stopped unexpectedly")));
        assert!(!a.voice.settings.busy(), "the finished job is dropped");
    }

    #[test]
    fn a_worker_disconnect_without_a_report_warns_and_clears_busy() {
        let mut a = dialog_app();
        a.voice.settings.models.insert("base".into(), ModelState::Downloading { received: 1, total: 2 });
        let (tx, rx) = std::sync::mpsc::sync_channel(16);
        // The worker vanished (a panic) without a terminal message.
        drop(tx);
        a.voice.settings.job = Some(Job { kind: JobKind::Download, cancel: Arc::new(AtomicBool::new(false)), rx });
        a.poll_voice_settings();
        assert!(a.toast.as_ref().is_some_and(|toast| toast.message.contains("stopped unexpectedly")), "{:?}", a.toast);
        assert!(matches!(a.voice.settings.models.get("base"), Some(ModelState::Available)), "the half state is cleared");
        assert!(!a.voice.settings.busy(), "the dead job is dropped");
    }

    #[test]
    fn closing_the_picker_cancels_the_download() {
        let fake = Arc::new(FakeModels::new(&[]));
        fake.script("base", vec![Step::Wait, Step::Progress(DownloadProgress::Installed)]);
        let mut a = voice_app(fake.clone());
        open(&mut a);
        a.on_key(Stroke::key("return"));
        a.on_key(Stroke::key("right"));
        a.on_key(Stroke::key("return"));
        wait_for(&mut a, "the worker to wait", |_| fake.waiting.load(Ordering::SeqCst));
        a.on_key(Stroke::key("escape"));
        assert!(a.dialogs.is_empty());
        assert!(!a.voice.settings.busy(), "the job is dropped with its picker");
        wait_for(&mut a, "the worker to see the cancel", |_| fake.cancelled.load(Ordering::SeqCst));
        assert!(!matches!(a.voice.settings.models.get("base"), Some(ModelState::Installed)), "the cancelled download installs nothing");
    }

    #[test]
    fn model_selection_persists_only_when_installed() {
        let fake = Arc::new(FakeModels::new(&[("base", ModelState::Installed)]));
        let mut a = voice_app(fake);
        let dir = std::env::temp_dir().join(format!("rally-voice-settings-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cli.json");
        std::fs::write(&path, "{\n  // keep this comment\n  \"theme\": { \"name\": \"nord\" }\n}\n").unwrap();
        a.config = crate::config::Config::load_from(path.clone());
        a.config_watch = Default::default();
        open(&mut a);
        // An available model cannot be selected: it offers a download instead.
        a.on_key(Stroke::key("up"));
        a.on_key(Stroke::key("return"));
        assert_eq!(a.dialogs.last().unwrap().purpose, "voice-confirm");
        a.on_key(Stroke::key("escape"));
        assert!(a.config.get("voice.model").is_none(), "nothing was persisted");
        // The installed one can.
        a.on_key(Stroke::key("down"));
        a.on_key(Stroke::key("return"));
        a.on_key(Stroke::key("return"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// keep this comment"), "unrelated config is preserved: {text}");
        let value = crate::config::parse_jsonc(&text).unwrap();
        assert_eq!(value["voice"]["model"], serde_json::json!("base"));
        assert_eq!(value["theme"]["name"], serde_json::json!("nord"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unwritable_config_does_not_claim_the_model_was_selected() {
        let fake = Arc::new(FakeModels::new(&[("base", ModelState::Installed)]));
        let mut a = voice_app(fake);
        let dir = std::env::temp_dir().join(format!("rally-voice-settings-ro-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        // The config path is a directory: the atomic rename cannot replace it.
        let path = dir.join("cli.json");
        std::fs::create_dir_all(&path).unwrap();
        a.config = crate::config::Config { raw: serde_json::json!({}), path, terminal_suspend: true };
        a.config_watch = Default::default();
        open(&mut a);
        a.on_key(Stroke::key("return")); // the installed model's actions
        a.on_key(Stroke::key("return")); // use
        assert_eq!(a.config.str("voice.model"), None, "the in-memory value is unchanged after a failed write");
        assert!(a.toast.as_ref().is_some_and(|toast| toast.message.contains("Could not save")), "{:?}", a.toast);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn managed_selection_switches_to_native_and_clears_a_legacy_model_dir() {
        let fake = Arc::new(FakeModels::new(&[("base", ModelState::Installed)]));
        let mut a = voice_app(fake);
        let dir = std::env::temp_dir().join(format!("rally-voice-managed-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cli.json");
        std::fs::write(
            &path,
            "{\n  // python prefs stay\n  \"voice\": { \"backend\": \"python\", \"python\": \"/opt/py\", \"sourceDir\": \"/opt/src\", \"model\": \"small.en\", \"modelDir\": \"/opt/models\" }\n}\n",
        )
        .unwrap();
        a.config = crate::config::Config::load_from(path.clone());
        a.config_watch = Default::default();
        open(&mut a);
        a.on_key(Stroke::key("down")); // tiny -> base (installed)
        a.on_key(Stroke::key("return")); // actions
        a.on_key(Stroke::key("return")); // use
        assert_eq!(a.config.str("voice.backend"), Some("native"));
        assert_eq!(a.config.str("voice.model"), Some("base"));
        assert!(a.config.get("voice.modelDir").is_none(), "the legacy model directory is cleared");
        assert_eq!(a.config.str("voice.python"), Some("/opt/py"), "python compatibility prefs are kept");
        assert_eq!(a.config.str("voice.sourceDir"), Some("/opt/src"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// python prefs stay"), "{text}");
        let value = crate::config::parse_jsonc(&text).unwrap();
        assert_eq!(value["voice"]["backend"], json!("native"));
        assert_eq!(value["voice"]["model"], json!("base"));
        assert!(value["voice"].get("modelDir").is_none(), "{value}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_managed_selection_does_not_partially_flip() {
        let fake = Arc::new(FakeModels::new(&[("base", ModelState::Installed)]));
        let mut a = voice_app(fake);
        let dir = std::env::temp_dir().join(format!("rally-voice-managed-fail-{}", crate::util::id_body(false)));
        std::fs::create_dir_all(&dir).unwrap();
        // The config path is a directory: the atomic rename cannot replace it.
        let path = dir.join("cli.json");
        std::fs::create_dir_all(&path).unwrap();
        a.config = crate::config::Config {
            raw: json!({ "voice": { "backend": "python", "model": "small.en", "modelDir": "/opt/models" } }),
            path,
            terminal_suspend: true,
        };
        a.config_watch = Default::default();
        open(&mut a);
        a.on_key(Stroke::key("down")); // tiny -> base (installed)
        a.on_key(Stroke::key("return")); // actions
        a.on_key(Stroke::key("return")); // use
        assert_eq!(a.config.str("voice.backend"), Some("python"), "no path is updated after a failed write");
        assert_eq!(a.config.str("voice.model"), Some("small.en"));
        assert_eq!(a.config.str("voice.modelDir"), Some("/opt/models"));
        assert!(a.toast.as_ref().is_some_and(|toast| toast.message.contains("Could not save")), "{:?}", a.toast);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backend_and_threads_changes_cancel_active_dictation() {
        let mut a = app();
        a.begin_voice_for_test(21);
        a.change_voice_setting("backend", 1);
        assert_eq!(a.voice.session_id, None, "the backend change replaces the worker");
        assert_eq!(a.config.str("voice.backend"), Some("python"));
        a.begin_voice_for_test(22);
        a.change_voice_setting("threads", 1);
        assert_eq!(a.voice.session_id, None, "threads are part of the worker configuration");
        assert!(a.config.get("voice.threads").is_some());
    }

    #[test]
    fn language_change_cancels_an_active_dictation_but_delivery_does_not() {
        let mut a = app();
        a.begin_voice_for_test(7);
        a.change_voice_setting("language", 1);
        assert_eq!(a.voice.session_id, None, "the old worker's result cannot land");
        assert_eq!(a.voice.phase, Phase::Idle);
        assert_eq!(a.config.str("voice.language"), Some("en"));
        a.begin_voice_for_test(8);
        a.change_voice_setting("delivery", 1);
        assert_eq!(a.voice.session_id, Some(8), "delivery is decided per recording");
        assert_eq!(a.config.bool("voice.autoSend"), Some(true));
    }

    #[test]
    fn auto_send_change_does_not_flip_an_in_flight_recording() {
        let mut a = app();
        a.voice.auto_send = false;
        a.begin_voice_for_test(9);
        a.change_voice_setting("delivery", 1);
        assert_eq!(a.config.bool("voice.autoSend"), Some(true));
        a.on_voice_event(rally_voice::Event { session: 9, kind: rally_voice::EventKind::Transcript("hello".into()) });
        // A submitted prompt clears the editor; this one only inserted the text for review.
        assert_eq!(a.editor.text, "hello");
        assert!(!a.voice.auto_send);
    }

    #[test]
    fn missing_model_error_offers_voice_settings() {
        // No model installed: the notification names the install route.
        let toast = voice_start_failure(
            "voice model 'base' is not installed at /x; run `rally voice download base --yes` or open /voice in rally".into(),
            true,
        );
        assert_eq!(toast.action, Some(("Install voice model".into(), "voice.settings".into())));
        // Other native failures keep the plain settings action.
        let toast = voice_start_failure("microphone unavailable".into(), true);
        assert_eq!(toast.action, Some(("Voice settings".into(), "voice.settings".into())));
        let toast = voice_start_failure("audio capture failed".into(), false);
        assert_eq!(toast.action, None, "the Python compatibility worker gets no voice picker action");
    }

    const LONG_CATALOG: &[ModelSpec] = &[ModelSpec {
        id: "long",
        name: "a very long multilingual speech recognition model name that must not break the dialog",
        filename: "a-very-long-file-name-for-the-speech-model-weights.bin",
        bytes: 987_654_321,
        estimated_ram_mb: 4_096,
        sha256: "ff",
        url: "https://example.invalid/long",
        engine: "whisper.cpp",
        languages: &["en", "fr", "ar"],
        licence: "MIT",
        recommended: false,
        speed_label: "fast",
        quality_label: "test",
        darija_note: "test",
    }];

    #[test]
    fn long_labels_render_and_stay_keyboard_accessible() {
        let fake = Arc::new(FakeModels::with_catalog(LONG_CATALOG, &[]));
        let mut a = voice_app(fake);
        open(&mut a);
        for (width, height) in [(50, 20), (100, 30)] {
            let lines = render(&mut a, width, height);
            assert!(lines.iter().any(|line| line.contains("Voice settings")), "{lines:?}");
        }
        // Every row is reachable with the keyboard.
        let mut seen = std::collections::HashSet::new();
        for _ in 0..8 {
            if let Some(value) = a.dialogs.last_mut().and_then(|dialog| dialog.sel()).and_then(|select| select.selected_value()) {
                seen.insert(value);
            }
            a.on_key(Stroke::key("down"));
        }
        assert!(seen.contains("model:long"));
        assert!(seen.contains("setting:backend"));
    }

    #[test]
    fn the_ram_unit_survives_the_medium_dialog() {
        // The real catalog with fake states: no model file, hash or network is touched.
        let fake = Arc::new(FakeModels::with_catalog(rally_voice::models::catalog(), &[]));
        let mut a = voice_app(fake);
        open(&mut a);
        let joined = render(&mut a, 180, 48).join("\n");
        // Detail rows are truncated to the dialog's detail width: the full weight
        // size and "~388 MB RAM" must both survive on the rendered screen.
        assert!(joined.contains("148.0 MB"), "{joined}");
        assert!(joined.contains("~388 MB RAM"), "{joined}");
    }

    #[test]
    fn removal_requires_confirmation_and_reports_failure() {
        let fake = Arc::new(FakeModels::new(&[("base", ModelState::Installed)]));
        *fake.remove_error.lock().unwrap() = Some("resource busy".into());
        let mut a = voice_app(fake.clone());
        open(&mut a);
        a.on_key(Stroke::key("return")); // the installed model's actions
        a.on_key(Stroke::key("down")); // Remove from disk
        a.on_key(Stroke::key("return"));
        assert_eq!(a.dialogs.last().unwrap().purpose, "voice-confirm");
        assert!(fake.removed().is_empty(), "nothing is removed before confirmation");
        a.on_key(Stroke::key("right"));
        a.on_key(Stroke::key("return"));
        wait_for(&mut a, "the removal failure", |a| a.toast.as_ref().is_some_and(|toast| toast.message.contains("resource busy")));
        wait_for(&mut a, "the job to end", |a| !a.voice.settings.busy());
        assert!(matches!(a.voice.settings.models.get("base"), Some(ModelState::Installed)), "a failed removal keeps the model");
        assert_eq!(fake.removed(), vec!["base".to_string()]);
    }

    #[test]
    fn filter_survives_background_updates() {
        let fake = Arc::new(FakeModels::new(&[]));
        fake.script("base", vec![Step::Wait, Step::Progress(DownloadProgress::Installed)]);
        let mut a = voice_app(fake.clone());
        open(&mut a);
        a.on_key(Stroke::key("return"));
        a.on_key(Stroke::key("right"));
        a.on_key(Stroke::key("return"));
        wait_for(&mut a, "the worker to wait", |_| fake.waiting.load(Ordering::SeqCst));
        a.on_key(Stroke::key("b"));
        a.on_key(Stroke::key("a"));
        assert_eq!(a.dialogs.last_mut().and_then(|dialog| dialog.sel()).map(|select| select.filter.clone()), Some("ba".into()));
        fake.release();
        wait_for(&mut a, "the install", |a| matches!(a.voice.settings.models.get("base"), Some(ModelState::Installed)));
        assert_eq!(a.dialogs.last_mut().and_then(|dialog| dialog.sel()).map(|select| select.filter.clone()), Some("ba".into()));
    }
}
