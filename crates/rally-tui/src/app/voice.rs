//! Voice dictation (`ctrl+d`): record the prompt, transcribe it, optionally send it.
//!
//! Capture, VAD and the speech-to-text worker live in `rally-voice`; this module is only the TUI
//! side: one [`rally_voice::Service`] for the whole process (warming the worker is the expensive
//! part, so it survives between recordings), one [`rally_voice::Session`] per recording, and the
//! level/transcript events folded back into the prompt.
//!
//! A recording is bound to the place it started: the conversation, tab and location, plus the
//! generation of the draft it was spoken over. Its transcript is delivered once, and only while
//! all of those still match; anything else (a cancelled session, a late or duplicate event, a
//! draft edited meanwhile) is dropped rather than typed into a prompt the user did not dictate to.

use super::{App, Route, Tab, Toast};
use super::voice_settings::voice_start_failure;
use crate::api::HostKey;
use rally_voice::EventKind;

/// Where a dictation is. Only `Recording` and `Transcribing` draw the indicator row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Recording,
    Transcribing,
}

/// The place and draft a recording belongs to, taken when it starts.
///
/// Identity is compared, not text: `route` names the conversation and its machine, `tab` the
/// open tab (which survives a session being a child), `location` the directory the prompt is
/// addressed to, and `draft` the editor's monotonic generation. That last one is what makes
/// "type something then undo it" or "leave and come back" count as a change even though the
/// text looks the same.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Origin {
    host: HostKey,
    route: Route,
    tab: Option<Tab>,
    location: String,
    draft: u64,
    /// Shell mode changes what Enter does, so a transcript recorded in normal mode must not be
    /// submitted as a shell command (or the other way round).
    shell: bool,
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
    /// The current recording, replaced on the next start. Dropping it is non-blocking: the
    /// session cancels and only joins a thread that already finished. Declared before `service`
    /// so its cancel is requested before the warm worker is dropped.
    session: Option<rally_voice::Session>,
    /// The warm STT worker, created on the first start.
    service: Option<rally_voice::Service>,
    /// The config the cached service was built from, with `autoSend` normalised out (the TUI
    /// reads that per delivery, so changing it must not reload the model).
    service_config: Option<rally_voice::Config>,
    /// `voice.autoSend`, copied when a recording starts: a config reload during the recording
    /// must not change what this one does with its transcript.
    pub(super) auto_send: bool,
    /// The origin of the recording in flight; consumed by its first terminal event.
    origin: Option<Origin>,
    /// `/voice` settings and the speech-model chooser (its model states and background job).
    pub settings: super::voice_settings::VoiceSettings,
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

/// The part of the voice config the warm worker depends on. `autoSend` is decided per delivery,
/// so flipping it must not throw the warm STT worker (and its model) away.
fn service_key(config: &rally_voice::Config) -> rally_voice::Config {
    let mut key = config.clone();
    key.auto_send = false;
    // `enabled` gates starting a recording, not the worker: toggling it must
    // not throw the warm model away either.
    key.enabled = true;
    key
}

impl App {
    /// `voice.dictate`: start dictating; while recording finish it (transcribe what was heard);
    /// while transcribing cancel it.
    pub(super) fn toggle_voice(&mut self) {
        match self.voice.phase {
            Phase::Idle => self.start_voice(),
            Phase::Recording => self.finish_voice(),
            Phase::Transcribing => self.cancel_voice(),
        }
    }

    /// Stop capture and keep what it recorded: the session transcribes it and reports back as
    /// events. The accepted id and origin stay valid until one of those events arrives.
    pub(super) fn finish_voice(&mut self) {
        if self.voice.phase != Phase::Recording {
            return;
        }
        if let Some(session) = &self.voice.session {
            session.finish();
        }
        self.dirty = true;
    }

    /// Stop the recording and discard it.
    ///
    /// The accepted session id and origin are cleared *before* the worker is asked to stop, so an
    /// event already queued in the channel (or a transcript the worker is still producing) can
    /// never be delivered afterwards.
    pub(super) fn cancel_voice(&mut self) {
        self.voice.session_id = None;
        self.voice.origin = None;
        if let Some(session) = &self.voice.session {
            session.cancel();
        }
        self.voice.phase = Phase::Idle;
        self.voice.level = 0.0;
        self.dirty = true;
    }

    fn start_voice(&mut self) {
        // The validated config: a bad `voice.*` block is reported and nothing starts, rather than
        // silently falling back to defaults the user did not ask for.
        let config = match rally_voice::Config::try_from_value(Some(&self.config.raw)) {
            Ok(config) => config,
            Err(error) => {
                self.toast(Toast::new("error", format!("Voice configuration: {error}")));
                return;
            }
        };
        if !config.enabled {
            // Dictation is on by default; this is the explicit opt-out
            // (`voice.enabled: false`, or the Dictation row in `/voice`).
            let mut toast = Toast::new(
                "warning",
                "Voice dictation is off (voice.enabled: false). Turn it back on in /voice settings.",
            );
            toast.action = Some(("Voice settings".into(), "voice.settings".into()));
            self.toast(toast);
            self.dirty = true;
            return;
        }
        self.voice.auto_send = config.auto_send;
        // Only the native backend uses Rally's model catalog; the Python compatibility
        // worker has its own model names, so its errors get no `/voice` action.
        let native_backend = matches!(&config.backend, rally_voice::Backend::Native);
        // Clone out first: the arms assign to `self.voice.service`, which a live borrow of it
        // would forbid.
        let key = service_key(&config);
        let existing = self.voice.service.clone();
        let service = match existing {
            Some(service) if self.voice.service_config.as_ref() == Some(&key) => service,
            _ => {
                // A changed voice config gets a fresh worker (and model); an unchanged one keeps
                // the warm process it already loaded.
                let service = rally_voice::Service::new(config);
                self.voice.service_config = Some(key);
                self.voice.service = Some(service.clone());
                service
            }
        };
        match service.start() {
            Ok(session) => {
                self.voice.session_id = Some(session.id());
                self.voice.origin = Some(self.voice_origin());
                // `Session::drop` is non-blocking: it cancels, and joins only a
                // thread that already finished. The old recording can therefore be
                // replaced right here on the UI thread.
                self.voice.session = Some(session);
                self.voice.level = 0.0;
                self.voice.phase = Phase::Recording;
            }
            Err(e) => {
                // Stay idle: the indicator must not claim a microphone that never opened.
                // `rally-voice` preflights the model before opening the mic; its error names
                // the fix, and the toast links `/voice` for the native backend.
                self.voice.phase = Phase::Idle;
                self.toast(voice_start_failure(crate::api::error_message(&e), native_backend));
            }
        }
        self.dirty = true;
    }

    /// The current place and draft generation, as an [`Origin`] compares it.
    fn voice_origin(&self) -> Origin {
        Origin {
            host: self.host.key(),
            route: self.route.clone(),
            tab: self.session_id().and_then(|id| {
                let root = self.store.root(id);
                self.tab_of(&root).cloned()
            }),
            location: self.location_dir(),
            draft: self.editor.generation(),
            shell: self.editor.shell,
        }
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
                let origin = self.end_voice_event();
                self.deliver_transcript(origin, &text);
            }
            EventKind::NoSpeech => {
                let _ = self.end_voice_event();
                self.info("No speech detected");
            }
            EventKind::Cancelled => {
                let _ = self.end_voice_event();
            }
            EventKind::Error(message) => {
                let _ = self.end_voice_event();
                self.toast(Toast::new("error", message));
            }
        }
    }

    /// A terminal event ends the accepted session: clear its id first so a duplicate (or a late
    /// `Started`/`Level`/`Transcript` from the same session) cannot touch the prompt or resubmit.
    /// The origin is handed back for the one caller that still needs it (the transcript).
    fn end_voice_event(&mut self) -> Option<Origin> {
        let origin = self.voice.origin.take();
        self.voice.session_id = None;
        self.voice.phase = Phase::Idle;
        self.voice.level = 0.0;
        self.dirty = true;
        origin
    }

    /// Put a finished transcript at the cursor, then send it when the user asked for that and
    /// every safety check still holds.
    fn deliver_transcript(&mut self, origin: Option<Origin>, text: &str) {
        // Exactly one delivery per recording: only the first terminal event carries the origin.
        let Some(origin) = origin else { return };
        let text = text.trim();
        if text.is_empty() {
            self.info("No speech detected");
            return;
        }
        let now = self.voice_origin();
        if now != origin {
            let message = if now.route != origin.route || now.host != origin.host || now.tab != origin.tab || now.location != origin.location {
                "Dictation discarded: the conversation changed"
            } else {
                "Dictation discarded: the draft changed"
            };
            self.toast(Toast::new("warning", message));
            return;
        }
        // Keep the dictated words from gluing onto what is already typed: a separator only
        // goes in when the character before the cursor is not whitespace.
        let attached = self.editor.text.get(..self.editor.cursor).and_then(|t| t.chars().next_back()).is_some_and(|c| !c.is_whitespace());
        let text = if attached { format!(" {text}") } else { text.to_string() };
        self.editor.insert(&text);
        self.after_edit();
        // The transcript is kept whatever happens next; only an auto-send that is still safe is
        // submitted. A dialog (or another layer) owning the prompt, or the terminal pane having
        // focus, means the user is not looking at this prompt: never submit behind their back.
        if !self.prompt_active() || self.right_focus {
            if self.voice.auto_send {
                self.info("Transcript ready");
            }
            return;
        }
        if self.voice.auto_send {
            self.submit("steer");
        }
    }
}

#[cfg(test)]
impl App {
    /// Begin a recording bound to the current draft without opening a microphone, so tests can
    /// drive the event state machine deterministically.
    pub(super) fn begin_voice_for_test(&mut self, session: u64) {
        self.voice.session_id = Some(session);
        self.voice.origin = Some(self.voice_origin());
        self.voice.phase = Phase::Recording;
        self.voice.level = 0.0;
    }
}
