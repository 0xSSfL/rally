//! Voice dictation for rally: microphone capture, voice activity detection,
//! and a warm speech-to-text worker shared by every session.
//!
//! The UI talks to [`Service`], gets a [`Session`] per recording, and drains
//! [`Event`]s from it. Capture and transcription run on their own threads so
//! the TUI never blocks on the microphone or the model.
//!
//! A recording ends in one of two ways: [`Session::cancel`] discards it (and
//! wins over everything else), or [`Session::finish`] stops capture and
//! transcribes the speech heard so far.

pub mod capture;
pub mod config;
pub mod models;
pub mod native;
pub mod stt;
pub mod vad;

pub use config::{Backend, Config};

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use stt::SttWorker;
use vad::{Vad, VadState};

/// Bytes in one 50 ms chunk of 16 kHz mono s16 audio (800 samples).
const CHUNK_BYTES: usize = 1600;
/// Bytes per millisecond of 16 kHz mono s16 audio (16 000 samples/s × 2 bytes / 1000).
const BYTES_PER_MS: u64 = 32;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// One thing that happened during a session.
///
/// A session delivers at most one terminal event: `Transcript`, `NoSpeech`,
/// `Cancelled` or `Error`.
#[derive(Debug, Clone, PartialEq)]
pub enum EventKind {
    /// The session thread is running.
    Started,
    /// Input level, 0.0..=1.0, one per 50 ms chunk.
    Level(f32),
    /// Speech was detected and is being transcribed.
    Transcribing,
    /// The recognized text.
    Transcript(String),
    /// No speech was heard; nothing was transcribed.
    NoSpeech,
    /// The session was cancelled by the user.
    Cancelled,
    /// Capture, WAV writing or transcription failed.
    Error(String),
}

/// An [`EventKind`] tagged with the session that produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub session: u64,
    pub kind: EventKind,
}

/// The two independent stop requests for one session.
///
/// `cancel` discards the recording and wins over everything; `finish` stops
/// capture and transcribes what was heard. Plain flags, so the capture poll
/// loop and the STT call can check them without taking a lock.
#[derive(Clone, Default)]
struct Control {
    cancel: Arc<AtomicBool>,
    finish: Arc<AtomicBool>,
}

impl Control {
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    fn finished(&self) -> bool {
        self.finish.load(Ordering::SeqCst)
    }

    fn stopped(&self) -> bool {
        self.cancelled() || self.finished()
    }

    fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    fn finish(&self) {
        self.finish.store(true, Ordering::SeqCst);
    }
}

/// Cheap-to-clone handle to the voice subsystem.
///
/// Holds the warm STT worker, so cloning a `Service` shares one worker, and
/// dropping the last clone kills it. The worker is started lazily: nothing is
/// spawned until the first warm-up or recording.
#[derive(Clone)]
pub struct Service {
    config: Config,
    stt: Arc<SttWorker>,
    warmed: Arc<AtomicBool>,
}

impl Service {
    pub fn new(config: Config) -> Self {
        Self {
            stt: Arc::new(SttWorker::new(config.clone())),
            config,
            warmed: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Preload the STT model in the background, at most once per service.
    pub fn warm(&self) {
        if self.warmed.swap(true, Ordering::SeqCst) {
            return;
        }
        let stt = Arc::clone(&self.stt);
        let warmed = Arc::clone(&self.warmed);
        let spawned = std::thread::Builder::new()
            .name("rally-voice-warm".to_string())
            .spawn(move || {
                if let Err(error) = stt.ensure() {
                    // Let the next recording retry instead of staying cold.
                    warmed.store(false, Ordering::SeqCst);
                    tracing::warn!(
                        target: "rally_voice",
                        %error,
                        "failed to warm the STT worker"
                    );
                }
            });
        if spawned.is_err() {
            self.warmed.store(false, Ordering::SeqCst);
        }
    }

    /// Start one recording. Capture is spawned synchronously, so a missing
    /// audio backend is reported here rather than as an event.
    ///
    /// The native backend is checked first: a build without it, or a missing
    /// model, is an error here rather than a failed recording after the
    /// microphone was opened. Nothing is ever downloaded from this path.
    pub fn start(&self) -> anyhow::Result<Session> {
        self.stt.preflight()?;
        self.warm();
        let mic = capture::Capture::spawn(&self.config)?;
        // Clone through the method (not `Arc::clone(&self.stt)`): the receiver
        // fixes the concrete type first, then the let unsizes to the trait
        // object. `Arc::clone` with an expected `Arc<dyn _>` can instead infer
        // the generic parameter as the trait object and reject the argument.
        let stt: Arc<dyn Transcriber> = self.stt.clone();
        self.start_with(Box::new(mic), stt)
    }

    /// Start a session around an already-created microphone and transcriber.
    /// Split out so the lifecycle is tested with deterministic fakes.
    fn start_with(
        &self,
        mic: Box<dyn AudioInput>,
        stt: Arc<dyn Transcriber>,
    ) -> anyhow::Result<Session> {
        let id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        let control = Control::default();
        let (tx, rx) = mpsc::channel();
        let thread_control = control.clone();
        let config = self.config.clone();
        let handle = std::thread::Builder::new()
            .name(format!("rally-voice-{id}"))
            .spawn(move || run_session(id, config, stt, mic, thread_control, tx))?;
        Ok(Session {
            id,
            control,
            rx,
            handle: Some(handle),
            cancel_reported: AtomicBool::new(false),
        })
    }
}

/// One recording. Events are drained with [`Session::try_recv`].
///
/// Dropping the session cancels it. Drop never blocks: a thread still busy in
/// capture or STT is detached and cleans itself up, never joined forever.
pub struct Session {
    id: u64,
    control: Control,
    rx: mpsc::Receiver<Event>,
    handle: Option<std::thread::JoinHandle<()>>,
    cancel_reported: AtomicBool,
}

impl Session {
    /// The id this session's [`Event::session`] carries.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Discard the recording and stop the session.
    ///
    /// Cancel wins over [`finish`](Self::finish): a queued transcript is
    /// dropped and only `Cancelled` is reported.
    pub fn cancel(&self) {
        self.control.cancel();
    }

    /// Stop capturing and transcribe the speech heard so far.
    ///
    /// Unlike [`cancel`](Self::cancel) this keeps the recording. Once
    /// transcription has started it is too late to cut it short: use `cancel`
    /// to discard a transcription already in flight.
    pub fn finish(&self) {
        self.control.finish();
    }

    /// Next event, if one is waiting. `None` also means the session is done.
    ///
    /// After [`cancel`](Self::cancel) every queued non-terminal event is
    /// discarded, so a transcript that was already in the queue can never be
    /// delivered.
    pub fn try_recv(&self) -> Option<Event> {
        loop {
            let event = match self.rx.try_recv() {
                Ok(event) => event,
                Err(_) => return None,
            };
            let terminal = matches!(&event.kind, EventKind::Cancelled);
            if terminal {
                if self.cancel_reported.swap(true, Ordering::SeqCst) {
                    continue;
                }
                return Some(event);
            }
            if self.control.cancelled() {
                if self.cancel_reported.swap(true, Ordering::SeqCst) {
                    continue;
                }
                return Some(Event {
                    session: self.id,
                    kind: EventKind::Cancelled,
                });
            }
            return Some(event);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel();
        let Some(handle) = self.handle.take() else {
            return;
        };
        // Never join a thread that may still be blocked in capture or STT.
        // It sees the cancel flag (poll slices, cancellable STT) and cleans up
        // its own RAII state; joining only when it already finished means
        // Drop itself can never block.
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

/// The microphone side of a session, so the lifecycle can be tested without a
/// real audio device.
pub(crate) trait AudioInput: Send {
    fn read_chunk(
        &mut self,
        buffer: &mut [u8],
        timeout: Duration,
        stop: &dyn Fn() -> bool,
    ) -> std::io::Result<capture::ReadOutcome>;
}

impl AudioInput for capture::Capture {
    fn read_chunk(
        &mut self,
        buffer: &mut [u8],
        timeout: Duration,
        stop: &dyn Fn() -> bool,
    ) -> std::io::Result<capture::ReadOutcome> {
        capture::Capture::read_chunk(self, buffer, timeout, stop)
    }
}

/// The transcription side of a session, so tests never need a Python worker.
trait Transcriber: Send + Sync {
    fn transcribe_guarded(&self, wav: &Path, cancel: &AtomicBool) -> anyhow::Result<String>;
}

impl Transcriber for SttWorker {
    fn transcribe_guarded(&self, wav: &Path, cancel: &AtomicBool) -> anyhow::Result<String> {
        SttWorker::transcribe_cancellable(self, wav, cancel)
    }
}

/// Sends events for one session, never emitting anything after a terminal
/// event and turning a pending cancel into exactly one `Cancelled`.
struct Emitter {
    id: u64,
    tx: mpsc::Sender<Event>,
    control: Control,
    terminal_sent: bool,
}

impl Emitter {
    fn new(id: u64, tx: mpsc::Sender<Event>, control: Control) -> Self {
        Self {
            id,
            tx,
            control,
            terminal_sent: false,
        }
    }

    fn emit(&mut self, kind: EventKind) {
        if self.terminal_sent {
            return;
        }
        if is_terminal(&kind) {
            self.terminal_sent = true;
        }
        let _ = self.tx.send(Event {
            session: self.id,
            kind,
        });
    }

    /// Emit unless the user cancelled; a cancel emits exactly one `Cancelled`.
    /// Returns false when the session must stop.
    fn live(&mut self, kind: EventKind) -> bool {
        if self.control.cancelled() {
            self.emit(EventKind::Cancelled);
            return false;
        }
        self.emit(kind);
        true
    }

    /// The last event: a pending cancel wins over `kind`.
    fn terminal(&mut self, kind: EventKind) {
        if self.control.cancelled() {
            self.emit(EventKind::Cancelled);
        } else {
            self.emit(kind);
        }
    }
}

fn is_terminal(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Transcript(_)
            | EventKind::NoSpeech
            | EventKind::Cancelled
            | EventKind::Error(_)
    )
}

fn run_session(
    id: u64,
    config: Config,
    stt: Arc<dyn Transcriber>,
    mut mic: Box<dyn AudioInput>,
    control: Control,
    tx: mpsc::Sender<Event>,
) {
    let mut emitter = Emitter::new(id, tx, control.clone());
    if !emitter.live(EventKind::Started) {
        return;
    }

    let mut vad = Vad::new(
        config.threshold_db,
        config.silence_ms,
        config.no_speech_ms,
        config.max_ms,
    );
    let capture_timeout = Duration::from_millis(config.capture_timeout_ms);
    // A wall guard independent of how fast (or slowly) audio arrives: the VAD
    // max already bounds a normal real-time stream, this also bounds a broken
    // one that trickles a byte at a time and would never reach the audio cap.
    let wall_deadline = Instant::now()
        + Duration::from_millis(config.max_ms.saturating_add(config.capture_timeout_ms));
    let mut pcm = Vec::new();
    let mut buffer = [0u8; CHUNK_BYTES];
    let mut captured = 0usize;
    let mut disconnect = None;

    loop {
        if control.stopped() || Instant::now() >= wall_deadline {
            break;
        }
        let outcome = mic.read_chunk(&mut buffer, capture_timeout, &|| control.stopped());
        match outcome {
            Ok(capture::ReadOutcome::Data(read)) => {
                let chunk = &buffer[..read];
                captured += read;
                let dbfs = capture::dbfs(chunk);
                if !emitter.live(EventKind::Level(capture::level(dbfs))) {
                    return;
                }
                pcm.extend_from_slice(chunk);
                let chunk_ms = (read as u64 / BYTES_PER_MS).max(1);
                match vad.push(dbfs, chunk_ms) {
                    VadState::Listening => {}
                    VadState::SpeechEnded | VadState::MaxDuration | VadState::NoSpeech => break,
                }
            }
            Ok(capture::ReadOutcome::Eof) => {
                disconnect =
                    Some("audio capture ended unexpectedly (microphone disconnected?)".to_string());
                break;
            }
            Ok(capture::ReadOutcome::TimedOut) => {
                disconnect = Some(format!(
                    "audio capture timed out after {} ms without audio",
                    config.capture_timeout_ms
                ));
                break;
            }
            Ok(capture::ReadOutcome::Stopped) => break,
            Err(error) => {
                disconnect = Some(format!("audio capture failed: {error}"));
                break;
            }
        }
    }

    // Dropping capture kills arecord/parec with a bounded wait.
    drop(mic);

    if control.cancelled() {
        emitter.terminal(EventKind::Cancelled);
        return;
    }
    if let Some(message) = disconnect {
        // A finish request that raced with the stream ending is not a loss.
        if !control.finished() {
            emitter.terminal(EventKind::Error(message));
            return;
        }
    }
    if captured == 0 {
        emitter.terminal(EventKind::Error(
            "audio capture stopped before any audio was recorded".to_string(),
        ));
        return;
    }
    if !vad.has_speech() {
        emitter.terminal(EventKind::NoSpeech);
        return;
    }

    if !emitter.live(EventKind::Transcribing) {
        return;
    }

    let wav_dir = config
        .wav_dir
        .clone()
        .unwrap_or_else(|| config.voice_dir());
    let mut wav = match capture::TempWav::create(&wav_dir, id) {
        Ok(wav) => wav,
        Err(error) => {
            emitter.terminal(EventKind::Error(format!(
                "failed to create WAV file: {error}"
            )));
            return;
        }
    };
    if let Err(error) = wav.write_wav(&pcm) {
        // TempWav::drop removes the partial file.
        emitter.terminal(EventKind::Error(format!("failed to write WAV: {error}")));
        return;
    }
    if control.cancelled() {
        emitter.terminal(EventKind::Cancelled);
        return;
    }

    let path = wav.path().to_path_buf();
    let result = stt.transcribe_guarded(&path, &control.cancel);
    if control.cancelled() {
        // Cancel wins even when the worker already produced text; TempWav's
        // drop removes the recording.
        emitter.terminal(EventKind::Cancelled);
        return;
    }
    if config.keep_wav {
        wav.keep();
    }
    match result {
        Ok(text) => emitter.terminal(EventKind::Transcript(text)),
        Err(error) => emitter.terminal(EventKind::Error(format!("transcription failed: {error}"))),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{
        CHUNK_BYTES, Config, Control, Event, EventKind, Service, Session, Transcriber, run_session,
    };
    use crate::capture::ReadOutcome;

    static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(1);

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rally-voice-lib-{tag}-{}-{}",
            std::process::id(),
            NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn config(dir: &Path) -> Config {
        let mut config = Config::default();
        config.wav_dir = Some(dir.to_path_buf());
        config.threshold_db = -40.0;
        config.silence_ms = 900;
        config.no_speech_ms = 6_000;
        config.max_ms = 30_000;
        config.capture_timeout_ms = 50;
        config.keep_wav = false;
        config
    }

    fn speech() -> Chunk {
        Chunk::Data(vec![0xE8, 0x03].repeat(CHUNK_BYTES / 2))
    }

    fn silence() -> Chunk {
        Chunk::Data(vec![0u8; CHUNK_BYTES])
    }

    enum Chunk {
        Data(Vec<u8>),
        Eof,
        TimedOut,
        Cancel,
    }

    struct FakeMic {
        chunks: VecDeque<Chunk>,
        finish_after: Option<usize>,
        finish: Arc<AtomicBool>,
        cancel: Arc<AtomicBool>,
        served: usize,
    }

    impl FakeMic {
        fn new(
            chunks: Vec<Chunk>,
            finish_after: Option<usize>,
            finish: Arc<AtomicBool>,
            cancel: Arc<AtomicBool>,
        ) -> Self {
            Self {
                chunks: chunks.into(),
                finish_after,
                finish,
                cancel,
                served: 0,
            }
        }
    }

    impl super::AudioInput for FakeMic {
        fn read_chunk(
            &mut self,
            buffer: &mut [u8],
            _timeout: Duration,
            stop: &dyn Fn() -> bool,
        ) -> io::Result<ReadOutcome> {
            if stop() {
                return Ok(ReadOutcome::Stopped);
            }
            match self.chunks.pop_front() {
                None | Some(Chunk::Eof) => Ok(ReadOutcome::Eof),
                Some(Chunk::TimedOut) => Ok(ReadOutcome::TimedOut),
                Some(Chunk::Cancel) => {
                    self.cancel.store(true, Ordering::SeqCst);
                    Ok(ReadOutcome::Stopped)
                }
                Some(Chunk::Data(data)) => {
                    let len = data.len().min(buffer.len());
                    buffer[..len].copy_from_slice(&data[..len]);
                    self.served += 1;
                    if self.finish_after == Some(self.served) {
                        self.finish.store(true, Ordering::SeqCst);
                    }
                    Ok(ReadOutcome::Data(len))
                }
            }
        }
    }

    struct FakeStt {
        text: String,
        cancel_on_transcribe: bool,
    }

    impl Transcriber for FakeStt {
        fn transcribe_guarded(&self, _wav: &Path, cancel: &AtomicBool) -> anyhow::Result<String> {
            if self.cancel_on_transcribe {
                cancel.store(true, Ordering::SeqCst);
            }
            if cancel.load(Ordering::SeqCst) {
                anyhow::bail!("cancelled");
            }
            Ok(self.text.clone())
        }
    }

    fn run(
        config: Config,
        chunks: Vec<Chunk>,
        finish_after: Option<usize>,
        stt: FakeStt,
    ) -> (Vec<EventKind>, Control) {
        let control = Control::default();
        let mic = FakeMic::new(
            chunks,
            finish_after,
            Arc::clone(&control.finish),
            Arc::clone(&control.cancel),
        );
        let (tx, rx) = mpsc::channel();
        run_session(1, config, Arc::new(stt), Box::new(mic), control.clone(), tx);
        let events = rx.try_iter().map(|event| event.kind).collect();
        (events, control)
    }

    fn fake_stt(text: &str) -> FakeStt {
        FakeStt {
            text: text.to_string(),
            cancel_on_transcribe: false,
        }
    }

    #[test]
    fn finish_transcribes_what_was_heard() {
        let dir = scratch("finish");
        let (events, _) = run(
            config(&dir),
            vec![speech(), speech(), speech(), speech()],
            Some(4),
            fake_stt("hello"),
        );
        assert!(events.contains(&EventKind::Transcribing));
        assert_eq!(
            events.last(),
            Some(&EventKind::Transcript("hello".to_string()))
        );
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "the WAV is removed after transcription"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn keep_wav_keeps_only_its_own_file() {
        let dir = scratch("keep");
        let unrelated = dir.join("unrelated.txt");
        std::fs::write(&unrelated, b"mine").unwrap();
        let mut config = config(&dir);
        config.keep_wav = true;
        let (events, _) = run(
            config,
            vec![speech(), speech(), speech(), speech()],
            Some(4),
            fake_stt("kept"),
        );
        assert_eq!(
            events.last(),
            Some(&EventKind::Transcript("kept".to_string()))
        );
        let wavs: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.as_str() != "unrelated.txt")
            .collect();
        assert_eq!(wavs.len(), 1, "exactly one kept WAV");
        assert!(unrelated.exists(), "unrelated file is untouched");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_during_transcription_discards_the_transcript() {
        let dir = scratch("cancel-stt");
        let stt = FakeStt {
            text: "too late".to_string(),
            cancel_on_transcribe: true,
        };
        let (events, _) = run(
            config(&dir),
            vec![speech(), speech(), speech(), speech()],
            Some(4),
            stt,
        );
        assert_eq!(events.last(), Some(&EventKind::Cancelled));
        assert!(
            !events
                .iter()
                .any(|kind| matches!(kind, EventKind::Transcript(_))),
            "no transcript may follow a cancel: {events:?}"
        );
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "the WAV is removed on cancel"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_before_start_emits_only_cancelled() {
        let dir = scratch("cancel-start");
        let control = Control::default();
        control.cancel();
        let mic = FakeMic::new(
            vec![speech()],
            None,
            Arc::clone(&control.finish),
            Arc::clone(&control.cancel),
        );
        let (tx, rx) = mpsc::channel();
        run_session(
            1,
            config(&dir),
            Arc::new(fake_stt("never")),
            Box::new(mic),
            control,
            tx,
        );
        let events: Vec<_> = rx.try_iter().map(|event| event.kind).collect();
        assert_eq!(events, vec![EventKind::Cancelled]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_wins_over_finish() {
        let dir = scratch("both");
        let control = Control::default();
        control.finish();
        control.cancel();
        let mic = FakeMic::new(
            vec![speech(), speech()],
            None,
            Arc::clone(&control.finish),
            Arc::clone(&control.cancel),
        );
        let (tx, rx) = mpsc::channel();
        run_session(
            1,
            config(&dir),
            Arc::new(fake_stt("never")),
            Box::new(mic),
            control,
            tx,
        );
        let events: Vec<_> = rx.try_iter().map(|event| event.kind).collect();
        assert_eq!(events, vec![EventKind::Cancelled]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stalled_capture_is_a_clear_error() {
        let dir = scratch("stall");
        let (events, _) = run(config(&dir), vec![Chunk::TimedOut], None, fake_stt("no"));
        assert!(
            matches!(events.last(), Some(EventKind::Error(message)) if message.contains("timed out")),
            "{events:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_disconnect_is_a_clear_error() {
        let dir = scratch("disconnect");
        let (events, _) = run(config(&dir), vec![Chunk::Eof], None, fake_stt("no"));
        assert!(
            matches!(events.last(), Some(EventKind::Error(message)) if message.contains("ended unexpectedly")),
            "{events:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn finish_without_speech_reports_no_speech() {
        let dir = scratch("silent");
        let (events, _) = run(
            config(&dir),
            vec![silence(), silence()],
            Some(2),
            fake_stt("should not run"),
        );
        assert_eq!(events.last(), Some(&EventKind::NoSpeech));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn manual_silence_mode_waits_for_finish_through_a_long_pause() {
        let dir = scratch("manual");
        let mut config = config(&dir);
        config.silence_ms = 0;
        let mut chunks = vec![speech(), speech(), speech(), speech()];
        chunks.extend(std::iter::repeat_with(silence).take(40)); // 2 s pause
        let (events, _) = run(config, chunks, Some(44), fake_stt("still here"));
        assert_eq!(
            events.last(),
            Some(&EventKind::Transcript("still here".to_string()))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn manual_silence_mode_still_honours_the_wall_guard() {
        let dir = scratch("manual-max");
        let mut config = config(&dir);
        config.silence_ms = 0;
        config.max_ms = 1_000;
        let chunks = std::iter::repeat_with(speech).take(40).collect();
        let (events, _) = run(config, chunks, None, fake_stt("capped"));
        assert_eq!(
            events.last(),
            Some(&EventKind::Transcript("capped".to_string()))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cancel_during_capture_discards_everything() {
        let dir = scratch("cancel-capture");
        let (events, _) = run(
            config(&dir),
            vec![speech(), speech(), Chunk::Cancel],
            None,
            fake_stt("never"),
        );
        assert_eq!(events.last(), Some(&EventKind::Cancelled));
        assert!(
            !events
                .iter()
                .any(|kind| matches!(kind, EventKind::Transcript(_))),
            "{events:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn finish_before_any_audio_is_an_error() {
        let dir = scratch("empty");
        let control = Control::default();
        control.finish();
        let mic = FakeMic::new(
            Vec::new(),
            None,
            Arc::clone(&control.finish),
            Arc::clone(&control.cancel),
        );
        let (tx, rx) = mpsc::channel();
        run_session(
            1,
            config(&dir),
            Arc::new(fake_stt("never")),
            Box::new(mic),
            control,
            tx,
        );
        let events: Vec<_> = rx.try_iter().map(|event| event.kind).collect();
        assert!(
            matches!(events.last(), Some(EventKind::Error(message)) if message.contains("before any audio")),
            "{events:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_queued_transcript_is_dropped_once_cancel_is_requested() {
        let (tx, rx) = mpsc::channel();
        tx.send(Event {
            session: 9,
            kind: EventKind::Transcript("late".to_string()),
        })
        .unwrap();
        let session = Session {
            id: 9,
            control: Control::default(),
            rx,
            handle: None,
            cancel_reported: AtomicBool::new(false),
        };
        session.cancel();
        assert_eq!(
            session.try_recv().map(|event| event.kind),
            Some(EventKind::Cancelled)
        );
        assert!(session.try_recv().is_none());
    }

    #[test]
    fn a_queued_event_is_delivered_without_cancel() {
        let (tx, rx) = mpsc::channel();
        tx.send(Event {
            session: 3,
            kind: EventKind::NoSpeech,
        })
        .unwrap();
        let session = Session {
            id: 3,
            control: Control::default(),
            rx,
            handle: None,
            cancel_reported: AtomicBool::new(false),
        };
        assert_eq!(
            session.try_recv().map(|event| event.kind),
            Some(EventKind::NoSpeech)
        );
    }

    #[test]
    fn simultaneous_sessions_get_unique_ids() {
        let service = Service::new(Config::default());
        let mic = || -> Box<dyn super::AudioInput> {
            Box::new(FakeMic::new(
                Vec::new(),
                None,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            ))
        };
        let stt = || -> Arc<dyn Transcriber> { Arc::new(fake_stt("")) };
        let first = service.start_with(mic(), stt()).unwrap();
        let second = service.start_with(mic(), stt()).unwrap();
        assert_ne!(first.id(), second.id());
    }
}
