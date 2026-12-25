//! Voice activity detection over fixed 50 ms chunks.
//!
//! The state machine only needs levels (dBFS) and chunk durations, so it is
//! exercised in unit tests without a microphone.

/// Minimum amount of speech (ms) before trailing silence can end the utterance.
pub const MIN_SPEECH_MS: u64 = 200;

/// What the capture loop should do after a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadState {
    /// Keep capturing.
    Listening,
    /// Speech was heard and the trailing silence is long enough: transcribe.
    SpeechEnded,
    /// Nothing above the threshold before the no-speech timeout.
    NoSpeech,
    /// The hard duration cap was reached.
    MaxDuration,
}

/// Speech/silence bookkeeping for one utterance.
#[derive(Debug, Clone)]
pub struct Vad {
    threshold_db: f64,
    silence_ms: u64,
    no_speech_ms: u64,
    max_ms: u64,
    elapsed_ms: u64,
    speech_ms: u64,
    silence_run_ms: u64,
}

impl Vad {
    /// `silence_ms == 0` means manual mode: trailing silence never ends the
    /// utterance, so the user decides when to finish. `max_ms` is still the
    /// mandatory wall guard in that mode.
    pub fn new(threshold_db: f64, silence_ms: u64, no_speech_ms: u64, max_ms: u64) -> Self {
        Self {
            threshold_db,
            silence_ms,
            no_speech_ms,
            max_ms,
            elapsed_ms: 0,
            speech_ms: 0,
            silence_run_ms: 0,
        }
    }

    /// Feed one chunk's level and duration; returns the resulting state.
    pub fn push(&mut self, dbfs: f64, chunk_ms: u64) -> VadState {
        self.elapsed_ms += chunk_ms;
        if dbfs >= self.threshold_db {
            self.speech_ms += chunk_ms;
            self.silence_run_ms = 0;
        } else if self.speech_ms >= MIN_SPEECH_MS {
            self.silence_run_ms += chunk_ms;
        }

        if self.silence_ms > 0
            && self.speech_ms >= MIN_SPEECH_MS
            && self.silence_run_ms >= self.silence_ms
        {
            VadState::SpeechEnded
        } else if self.elapsed_ms >= self.max_ms {
            VadState::MaxDuration
        } else if self.speech_ms < MIN_SPEECH_MS && self.elapsed_ms >= self.no_speech_ms {
            VadState::NoSpeech
        } else {
            VadState::Listening
        }
    }

    /// Whether enough speech was heard to be worth transcribing.
    pub fn has_speech(&self) -> bool {
        self.speech_ms >= MIN_SPEECH_MS
    }

    /// Speech seen so far, in milliseconds.
    pub fn speech_ms(&self) -> u64 {
        self.speech_ms
    }

    /// Audio processed so far, in milliseconds.
    pub fn elapsed_ms(&self) -> u64 {
        self.elapsed_ms
    }
}

#[cfg(test)]
mod tests {
    use super::{MIN_SPEECH_MS, Vad, VadState};

    const SPEECH: f64 = -20.0;
    const SILENCE: f64 = -80.0;

    fn vad() -> Vad {
        Vad::new(-40.0, 900, 6_000, 30_000)
    }

    /// Push `ms` of a constant level in 50 ms chunks, stopping at the first non-listening state.
    fn push(vad: &mut Vad, dbfs: f64, ms: u64) -> VadState {
        let mut state = VadState::Listening;
        let mut remaining = ms;
        while remaining > 0 {
            let chunk = remaining.min(50);
            state = vad.push(dbfs, chunk);
            remaining -= chunk;
            if state != VadState::Listening {
                return state;
            }
        }
        state
    }

    #[test]
    fn silence_times_out_with_no_speech() {
        let mut vad = vad();
        assert_eq!(push(&mut vad, SILENCE, 6_000), VadState::NoSpeech);
        assert!(!vad.has_speech());
    }

    #[test]
    fn speech_then_silence_ends_the_utterance() {
        let mut vad = vad();
        assert_eq!(push(&mut vad, SPEECH, MIN_SPEECH_MS), VadState::Listening);
        assert_eq!(push(&mut vad, SILENCE, 900), VadState::SpeechEnded);
        assert!(vad.has_speech());
    }

    #[test]
    fn silence_shorter_than_the_tail_keeps_listening() {
        let mut vad = vad();
        push(&mut vad, SPEECH, MIN_SPEECH_MS);
        assert_eq!(push(&mut vad, SILENCE, 850), VadState::Listening);
        assert_eq!(push(&mut vad, SILENCE, 50), VadState::SpeechEnded);
    }

    #[test]
    fn a_short_blip_is_ignored() {
        let mut vad = vad();
        assert_eq!(push(&mut vad, SPEECH, 100), VadState::Listening);
        // A 100 ms blip is not speech, so the 900 ms tail rule never fires.
        assert_eq!(push(&mut vad, SILENCE, 1_000), VadState::Listening);
        assert!(!vad.has_speech());
        // It still times out like plain silence.
        assert_eq!(push(&mut vad, SILENCE, 4_900), VadState::NoSpeech);
    }

    #[test]
    fn speech_stops_at_the_max_duration() {
        let mut vad = vad();
        assert_eq!(push(&mut vad, SPEECH, 30_000), VadState::MaxDuration);
        assert!(vad.has_speech());
        assert_eq!(vad.elapsed_ms(), 30_000);
    }

    #[test]
    fn threshold_is_inclusive() {
        let mut vad = vad();
        assert_eq!(push(&mut vad, -40.0, MIN_SPEECH_MS), VadState::Listening);
        assert_eq!(vad.speech_ms(), MIN_SPEECH_MS);
    }

    #[test]
    fn zero_silence_keeps_listening_through_a_long_pause() {
        let mut vad = Vad::new(-40.0, 0, 6_000, 30_000);
        assert_eq!(push(&mut vad, SPEECH, MIN_SPEECH_MS), VadState::Listening);
        // In manual mode a pause far beyond the normal tail does not end it.
        assert_eq!(push(&mut vad, SILENCE, 20_000), VadState::Listening);
        assert!(vad.has_speech());
    }

    #[test]
    fn zero_silence_still_honours_the_wall_guard() {
        let mut vad = Vad::new(-40.0, 0, 6_000, 30_000);
        push(&mut vad, SPEECH, MIN_SPEECH_MS);
        push(&mut vad, SILENCE, 20_000);
        assert_eq!(push(&mut vad, SILENCE, 9_800), VadState::MaxDuration);
    }

    #[test]
    fn zero_silence_still_times_out_without_speech() {
        let mut vad = Vad::new(-40.0, 0, 6_000, 30_000);
        assert_eq!(push(&mut vad, SILENCE, 6_000), VadState::NoSpeech);
    }
}
