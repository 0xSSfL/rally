//! Voice dictation (`alt+v`): record the prompt, transcribe it, optionally send it.
//!
//! Capture, VAD and the speech-to-text worker live in `rally-voice`; this module is only the TUI
//! side: one [`rally_voice::Service`] for the whole process (warming the worker is the expensive
//! part, so it survives between recordings), one [`rally_voice::Session`] per recording, and the
//! level/transcript events folded back into the prompt.

use super::{App, Toast};
use rally_voice::EventKind;

/// Where a dictation is. Only `Recording` and `Transcribing` draw the indicator row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Recording,
    Transcribing,
}

/// The TUI's voice state.
#[derive(Default)]
pub struct Voice {
    pub phase: Phase,
    /// The latest capture level, `0.0..=1.0`, for the indicator's meter.
    pub level: f32,
    /// The session whose events we accept. A session that was replaced (new recording, or a
    /// cancel followed by a start) must not be able to type its late transcript into the prompt,
    /// so every event is checked against this id.
    pub(super) session_id: Option<u64>,
    /// The current recording. Kept after it ends because dropping it joins its thread; the next
    /// start replaces it. Declared before `service` so it is dropped first: the session's thread
    /// may still be talking to the worker the service owns.
    session: Option<rally_voice::Session>,
    /// The warm STT worker, created on the first start.
    service: Option<rally_voice::Service>,
    /// `voice.autoSend`, copied when the service is created: the service does not expose its
    /// config back, and the TUI needs it when the transcript arrives.
    pub(super) auto_send: bool,
}

impl Voice {
    /// The indicator's 8-cell meter. Each cell is one eighth of the range and fills from the
    /// left, its height following how much of that eighth the level covers, so quiet speech
    /// still shows a low block instead of an empty bar.
    pub fn meter(&self) -> String {
        const CELLS: usize = 8;
        const HEIGHTS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let level = self.level.clamp(0.0, 1.0);
        (0..CELLS)
            .map(|i| {
                let fill = (level * CELLS as f32 - i as f32).clamp(0.0, 1.0);
                if fill == 0.0 { ' ' } else { HEIGHTS[((fill * (HEIGHTS.len() - 1) as f32).round() as usize).min(HEIGHTS.len() - 1)] }
            })
            .collect()
    }
}

impl App {
    /// `voice.dictate`: start dictating, or stop the one in progress.
    pub(super) fn toggle_voice(&mut self) {
        match self.voice.phase {
            Phase::Idle => self.start_voice(),
            Phase::Recording | Phase::Transcribing => self.cancel_voice(),
        }
    }

    /// Stop the capture and discard what it recorded.
    pub(super) fn cancel_voice(&mut self) {
        if let Some(session) = &self.voice.session {
            session.cancel();
        }
        self.voice.phase = Phase::Idle;
        self.voice.level = 0.0;
        self.dirty = true;
    }

    fn start_voice(&mut self) {
        // Clone out first: the `None` arm assigns to `self.voice.service`, which a live borrow
        // of it in the match scrutinee would forbid.
        let existing = self.voice.service.clone();
        let service = match existing {
            Some(service) => service,
            None => {
                // `Config::from_value` takes the whole rally config object and reads `voice.*`
                // from it (the same shape `rally-voice` tests against).
                let config = rally_voice::Config::from_value(Some(&self.config.raw));
                self.voice.auto_send = config.auto_send;
                let service = rally_voice::Service::new(config);
                self.voice.service = Some(service.clone());
                service
            }
        };
        match service.start() {
            Ok(session) => {
                self.voice.session_id = Some(session.id());
                // Dropping a Session joins its thread, and a cancelled session may still be
                // waiting on the STT worker's Python process: reap the old one on a detached
                // thread so the UI never blocks on that join. The session thread holds its own
                // Arc to the worker, so it keeps the worker alive while it finishes.
                if let Some(old) = self.voice.session.replace(session) {
                    std::thread::spawn(move || drop(old));
                }
                self.voice.level = 0.0;
                self.voice.phase = Phase::Recording;
            }
            Err(e) => {
                // Stay idle: the indicator must not claim a microphone that never opened.
                self.voice.phase = Phase::Idle;
                self.toast_error(&e);
            }
        }
        self.dirty = true;
    }

    /// Drain the capture thread's events into the UI. Called from [`App::tick`].
    pub(super) fn poll_voice(&mut self) {
        loop {
            let Some(event) = self.voice.session.as_ref().and_then(|s| s.try_recv()) else { break };
            self.on_voice_event(event);
        }
    }

    pub(super) fn on_voice_event(&mut self, event: rally_voice::Event) {
        if Some(event.session) != self.voice.session_id {
            return;
        }
        self.dirty = true;
        match event.kind {
            EventKind::Started => self.voice.phase = Phase::Recording,
            EventKind::Level(level) => self.voice.level = level,
            EventKind::Transcribing => self.voice.phase = Phase::Transcribing,
            EventKind::Transcript(text) => {
                self.voice.phase = Phase::Idle;
                self.voice.level = 0.0;
                self.insert_transcript(&text);
            }
            EventKind::NoSpeech => {
                self.voice.phase = Phase::Idle;
                self.voice.level = 0.0;
                self.info("No speech detected");
            }
            EventKind::Cancelled => {
                self.voice.phase = Phase::Idle;
                self.voice.level = 0.0;
            }
            EventKind::Error(message) => {
                self.voice.phase = Phase::Idle;
                self.voice.level = 0.0;
                self.toast(Toast::new("error", message));
            }
        }
    }

    /// Put a finished transcript at the cursor, then send it when the user asked for that.
    fn insert_transcript(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            self.info("No speech detected");
            return;
        }
        // Keep the dictated words from gluing onto what is already typed: a separator only
        // goes in when the character before the cursor is not whitespace.
        let attached = self.editor.text.get(..self.editor.cursor).and_then(|t| t.chars().next_back()).is_some_and(|c| !c.is_whitespace());
        let text = if attached { format!(" {text}") } else { text.to_string() };
        self.editor.insert(&text);
        self.after_edit();
        if !self.dialogs.is_empty() {
            // The prompt is behind a dialog: keep the words, but do not submit what the user
            // cannot see. They can send it once the dialog closes.
            self.info("Transcript ready");
        } else if self.voice.auto_send && self.prompt_active() {
            self.submit("steer");
        }
    }
}
