# Phase 108 — Voice dictation

## What was done

The prompt can be dictated: `alt+v` by default (`voice.dictate`) starts the
microphone, an energy VAD detects the end of the utterance, the audio is
transcribed locally and the transcript is inserted at the cursor and sent
automatically. The goal is "press once, speak, done" with no typing.

- **`crates/rally-voice/`, a new workspace crate** (no new external
  dependencies; `anyhow`, `serde`, `serde_json`, `tracing`, `rally-util`):
  - `capture.rs` — microphone capture by shelling out to `arecord` (ALSA,
    16 kHz mono s16 raw) with `parec` as the fallback when `arecord` is not
    installed; RMS/dBFS level helpers and a WAV writer. Measured on this
    machine: `arecord` captures fine, `parec` produced no bytes, so `arecord`
    is tried first.
  - `vad.rs` — a pure 50 ms-chunk state machine: the utterance ends after
    ~900 ms of silence once at least 200 ms of speech was heard, with a 6 s
    no-speech timeout and a 30 s hard cap. Unit-tested without a microphone.
  - `stt.rs` — the warm speech-to-text worker: one Python process
    (`python -m voice_agent.stt_worker <model> [<model_dir>]`, whisper
    `base.en`) reused by every session, respawned once if it dies. The worker
    protocol is `ready` on startup, then one WAV path line per request and one
    transcript line per answer; a line starting with `__ERROR__` is an error.
    stderr goes to `<cache>/voice/stt.log`.
  - `config.rs` — `Config` with defaults from `RALLY_VOICE_PYTHON`,
    `RALLY_VOICE_SOURCE`, `RALLY_VOICE_MODEL_DIR`, `RALLY_VOICE_MODEL` (else the
    local `~/Work/voice-agent` venv and model when they exist, else
    `python3`), overridden by the `voice.*` block of `cli.json` (`python`,
    `sourceDir`, `model`, `modelDir`, `autoSend`, `thresholdDb`, `silenceMs`,
    `noSpeechMs`, `maxMs`, `device`, `keepWav`, `wavDir`). `autoSend` defaults
    to **true**; configured paths expand a leading `~`.
  - `lib.rs` — `Service` (clone shares the warm worker) and `Session` (one
    recording; `Drop` cancels and joins). Events: `Started`, `Level`,
    `Transcribing`, `Transcript`, `NoSpeech`, `Cancelled`, `Error`. Capture
    that ends before any audio was recorded is an `Error`, not a false
    "No speech".
- **TUI wiring (`crates/rally-tui`)**:
  - `src/app/voice.rs` — the `Voice` state (phase, level meter, one session id
    whose events are accepted so a replaced session cannot type late text, the
    service, the copied `autoSend`). A finished session is detached before a
    new one starts so joining it never blocks the UI thread.
  - `src/app/input.rs` — `voice.dictate` is offered only while the prompt is
    active; plain `esc` cancels a recording or transcription before any other
    escape binding.
  - `src/app/commands.rs` — the `voice.dictate` command arm.
  - `src/app/view.rs` — one indicator row while listening (`● listening`, an
    8-cell meter, the actual bound key and `esc cancel`) or transcribing; the
    idle prompt box is unchanged.
  - `src/app/mod.rs` — `poll_voice()` in `tick()`, and a dictation in progress
    counts as animating.
  - `src/keymap/defs.rs` — `("voice.dictate", "alt+v", ...)`; the definition
    count guards and README were updated.
- Transient WAVs live under rally's own cache dir (`<cache>/voice/`) and are
  deleted after transcription unless `keepWav` is set.

## Files changed

- `crates/rally-voice/` (new): `Cargo.toml`, `src/lib.rs`, `src/config.rs`,
  `src/vad.rs`, `src/capture.rs`, `src/stt.rs`.
- `crates/rally-tui/Cargo.toml` (path dependency on `rally-voice`),
  `src/app/voice.rs` (new), `src/app/input.rs`, `src/app/commands.rs`,
  `src/app/view.rs`, `src/app/mod.rs`, `src/app/tests.rs`,
  `src/app/prefix_tests.rs`, `src/keymap/defs.rs`, `src/keymap/mod.rs`.
- `README.md` (voice section), `context.md` and `AGENTS.md` (the crate list is
  19 now), `Cargo.lock`.

## Tests run

- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-voice` → 24 passed, 0 failed.
- `TMPDIR=/var/tmp/rally-tmp cargo test -p rally-tui --lib voice` → 3 passed,
  0 failed.
- `TMPDIR=/var/tmp/rally-tmp cargo test --workspace --no-fail-fast` → every
  target green except two that are unrelated to this branch and reproduce
  without it:
  - `rally-tui --lib`: 945 passed, 1 failed
    (`app::factory_tests::down_and_up_move_the_selection_and_enter_expands_the_row`
    asserts a "Claims" heading that is clipped at the test's 100x24 size).
  - `rally-core --test team_review_runtime`: 1 failed
    (`a_reviewer_blocks_a_defect_routes_it_and_approves_the_corrected_artifact`
    asserts the routed message repeats the finding title; the fixture's
    summary differs).
- Live PTY check (release binary in tmux, isolated HOME/XDG): `alt+v` showed
  the listening row; a spoken clip ("Open the terminal and list the files in
  this project.") was transcribed exactly and sent automatically, creating a
  session with that title. `ctrl+q` (user override) also started recording.

## Notes

- The STT side reuses the existing `voice_agent.stt_worker` from
  `~/Work/voice-agent`; nothing from `voice-agent-rs` was used.
- `parec` is only a fallback: on this machine it produced no audio.
- The installed `~/.local/bin/rally` is updated only after this lands on
  `main`.
