//! Voice dictation for rally: microphone capture, voice activity detection,
//! and a warm speech-to-text worker shared by every session.
//!
//! The UI talks to [`Service`], gets a [`Session`] per recording, and drains
//! [`Event`]s from it. Capture and transcription run on their own threads so
//! the TUI never blocks on the microphone or the model.

pub mod capture;
pub mod config;
pub mod stt;
pub mod vad;

pub use config::Config;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;

use stt::SttWorker;
use vad::{Vad, VadState};

/// Bytes in one 50 ms chunk of 16 kHz mono s16 audio (800 samples).
const CHUNK_BYTES: usize = 1600;
/// Bytes per millisecond of 16 kHz mono s16 audio (16 000 samples/s × 2 bytes / 1000).
const BYTES_PER_MS: u64 = 32;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// One thing that happened during a session.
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

/// Cheap-to-clone handle to the voice subsystem.
///
/// Holds the warm STT worker, so cloning a `Service` shares one Python process,
/// and dropping the last clone kills it.
#[derive(Clone)]
pub struct Service {
    config: Config,
    stt: Arc<SttWorker>,
}

impl Service {
    pub fn new(config: Config) -> Self {
        let stt = Arc::new(SttWorker::new(config.clone()));
        Self { config, stt }
    }

    /// Preload the STT model in the background.
    pub fn warm(&self) {
        let stt = Arc::clone(&self.stt);
        let _ = std::thread::Builder::new()
            .name("rally-voice-warm".to_string())
            .spawn(move || {
                if let Err(error) = stt.ensure() {
                    tracing::warn!(
                        target: "rally_voice",
                        %error,
                        "failed to warm the STT worker"
                    );
                }
            });
    }

    /// Start one recording. Capture is spawned synchronously, so a missing
    /// audio backend is reported here rather than as an event.
    pub fn start(&self) -> anyhow::Result<Session> {
        let id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        self.warm();
        let capture = capture::Capture::spawn(&self.config)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        let handle = {
            let config = self.config.clone();
            let stt = Arc::clone(&self.stt);
            let cancel = Arc::clone(&cancel);
            std::thread::Builder::new()
                .name(format!("rally-voice-{id}"))
                .spawn(move || run_session(id, config, stt, capture, cancel, tx))?
        };
        Ok(Session {
            id,
            cancel,
            rx,
            handle: Some(handle),
        })
    }
}

/// One recording. Events are drained with [`Session::try_recv`].
///
/// Dropping the session cancels it and waits for its thread.
pub struct Session {
    id: u64,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<Event>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Session {
    /// The id this session's [`Event::session`] carries.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Ask the session to stop. The thread kills capture and emits `Cancelled`.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Next event, if one is waiting. `None` also means the session is done.
    pub fn try_recv(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn run_session(
    id: u64,
    config: Config,
    stt: Arc<SttWorker>,
    mut mic: capture::Capture,
    cancel: Arc<AtomicBool>,
    tx: mpsc::Sender<Event>,
) {
    let send = |kind: EventKind| {
        let _ = tx.send(Event { session: id, kind });
    };
    send(EventKind::Started);

    let mut vad = Vad::new(
        config.threshold_db,
        config.silence_ms,
        config.no_speech_ms,
        config.max_ms,
    );
    let mut pcm = Vec::new();
    let mut buffer = [0u8; CHUNK_BYTES];
    let mut captured = 0usize;

    loop {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let read = match mic.read_chunk(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) => {
                send(EventKind::Error(format!("audio capture failed: {error}")));
                return;
            }
        };
        captured += read;
        let chunk = &buffer[..read];
        let dbfs = capture::dbfs(chunk);
        send(EventKind::Level(capture::level(dbfs)));
        pcm.extend_from_slice(chunk);
        let chunk_ms = (read as u64 / BYTES_PER_MS).max(1);
        match vad.push(dbfs, chunk_ms) {
            VadState::Listening => {}
            VadState::SpeechEnded | VadState::MaxDuration | VadState::NoSpeech => break,
        }
    }

    // Dropping capture kills arecord/parec.
    drop(mic);

    match end_outcome(cancel.load(Ordering::SeqCst), captured, vad.has_speech()) {
        EndOutcome::Cancelled => {
            send(EventKind::Cancelled);
            return;
        }
        EndOutcome::EmptyCapture => {
            send(EventKind::Error(
                "audio capture stopped before any audio was recorded".to_string(),
            ));
            return;
        }
        EndOutcome::NoSpeech => {
            send(EventKind::NoSpeech);
            return;
        }
        EndOutcome::Transcribe => {}
    }

    send(EventKind::Transcribing);
    let wav = wav_path(&config, id);
    if let Err(error) = capture::write_wav(&wav, &pcm) {
        send(EventKind::Error(format!("failed to write WAV: {error}")));
        return;
    }

    let result = stt.transcribe(&wav);
    if cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(&wav);
        send(EventKind::Cancelled);
        return;
    }
    if !config.keep_wav {
        let _ = std::fs::remove_file(&wav);
    }
    match result {
        Ok(text) => send(EventKind::Transcript(text)),
        Err(error) => send(EventKind::Error(error.to_string())),
    }
}

fn wav_path(config: &Config, id: u64) -> std::path::PathBuf {
    config
        .wav_dir
        .clone()
        .unwrap_or_else(|| config.voice_dir())
        .join(format!("voice-{id}.wav"))
}

/// What a stopped capture means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndOutcome {
    Cancelled,
    /// Capture exited before delivering a single byte (busy device, no input).
    EmptyCapture,
    /// Audio arrived but none of it qualified as speech.
    NoSpeech,
    /// Speech was heard: write the WAV and transcribe.
    Transcribe,
}

/// Decide what to report once capture stopped.
///
/// An immediate capture exit must surface as an error rather than as "no
/// speech": a busy or missing device would otherwise look like a silent room.
fn end_outcome(cancelled: bool, captured: usize, has_speech: bool) -> EndOutcome {
    if cancelled {
        EndOutcome::Cancelled
    } else if captured == 0 {
        EndOutcome::EmptyCapture
    } else if has_speech {
        EndOutcome::Transcribe
    } else {
        EndOutcome::NoSpeech
    }
}

#[cfg(test)]
mod tests {
    use super::{EndOutcome, end_outcome};

    #[test]
    fn cancel_wins_over_everything() {
        assert_eq!(end_outcome(true, 0, false), EndOutcome::Cancelled);
        assert_eq!(end_outcome(true, 1600, true), EndOutcome::Cancelled);
    }

    #[test]
    fn an_empty_capture_is_an_error() {
        assert_eq!(end_outcome(false, 0, false), EndOutcome::EmptyCapture);
    }

    #[test]
    fn audio_without_speech_is_no_speech() {
        assert_eq!(end_outcome(false, 1600, false), EndOutcome::NoSpeech);
    }

    #[test]
    fn speech_is_transcribed() {
        assert_eq!(end_outcome(false, 3200, true), EndOutcome::Transcribe);
    }
}
