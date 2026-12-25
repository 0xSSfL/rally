//! The native speech-to-text engine: whisper.cpp in rally's own warm helper.
//!
//! The UI never runs inference itself. [`crate::stt::SttWorker`] starts the
//! running rally executable as a child with
//! `--rally-voice-worker <model-id> <model-path> <language> <threads>`, and the
//! binary hands that argument list to [`maybe_run_worker`] before any CLI,
//! global state, config, logging or network setup. The helper loads the model
//! once, prints `ready`, and then answers one WAV path per line with one
//! single-line UTF-8 transcript (the same line protocol the Python
//! compatibility worker speaks). A line starting with `__ERROR__` is a failure.
//!
//! Because inference lives in that child, the existing deadline, cancel,
//! restart and idle-warm supervision in [`crate::stt`] bounds it: killing the
//! helper is what cancels a transcription.
//!
//! The helper is CPU-only and network-free. It reads exactly the model path it
//! was given, verifies it against the pinned catalog entry, and never
//! downloads anything: a missing or corrupt model is an error that points at
//! `/voice` or `rally voice download`. whisper.cpp is linked into the binary,
//! so running it needs no Python, CMake, libclang or C++ toolchain.
//!
//! Every request gets a fresh whisper state and runs with `no_context`, so one
//! utterance can never become the prompt for the next. All whisper print
//! flags are off and the C++ logging hooks are silenced; stdout carries only
//! `ready` and protocol answers.

/// The argv marker the binary checks before doing anything else.
pub const WORKER_ARG: &str = "--rally-voice-worker";

/// Largest WAV the helper will read. One hour of 16 kHz mono s16 is ~115 MB,
/// and the session wall guard is at most one hour, so this covers every WAV
/// rally itself can produce while keeping a hostile path bounded.
pub const MAX_WAV_BYTES: u64 = 128 * 1024 * 1024;

/// Whether the native engine was compiled into this build.
///
/// This is a compile-time fact, so callers (the TUI chooser, the CLI) can
/// report "native STT unavailable" without spawning a helper, hashing a model
/// or touching the network.
#[cfg(feature = "native-stt")]
pub fn available() -> bool {
    true
}

/// Whether the native engine was compiled into this build.
#[cfg(not(feature = "native-stt"))]
pub fn available() -> bool {
    false
}

/// Run the native helper if (and only if) `argv` asks for it.
///
/// Returns `None` for a normal command line, so the binary continues into its
/// regular CLI. When the marker is present it returns the helper's exit code:
/// `0` on a clean EOF, `1` for a runtime failure and `2` for bad arguments.
pub fn maybe_run_worker(argv: &[String]) -> Option<i32> {
    // The binary passes `std::env::args().skip(1)`, so argv starts with the
    // marker. Anything that does not is a normal command line and must fall
    // through to the CLI untouched.
    if argv.first().map(String::as_str) != Some(WORKER_ARG) {
        return None;
    }
    let args = &argv[1..];
    #[cfg(feature = "native-stt")]
    {
        Some(engine::run_worker(args))
    }
    #[cfg(not(feature = "native-stt"))]
    {
        let _ = args;
        eprintln!(
            "rally voice worker: native speech-to-text is not available in this rally build"
        );
        Some(1)
    }
}

#[cfg(feature = "native-stt")]
mod engine {
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};

    use anyhow::Context;
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    use super::{MAX_WAV_BYTES, WORKER_ARG};
    use crate::config::{LANGUAGES, THREADS_MAX, THREADS_MIN};
    use crate::models::ModelSpec;

    /// Longest single-line transcript the helper emits (the supervisor's own
    /// line limit is one byte more, for the newline).
    const TRANSCRIPT_MAX: usize = 1024 * 1024 - 1;
    /// Longest error text put on the protocol line.
    const ERROR_MAX: usize = 4 * 1024;
    /// Longest request line (including its newline) accepted on stdin.
    const REQUEST_LINE_MAX: usize = 4096;
    /// Samples per second the WAV must carry.
    const SAMPLE_RATE: u32 = 16_000;

    struct WorkerArgs {
        model: String,
        model_path: String,
        language: String,
        threads: i32,
    }

    /// Entry point for `rally --rally-voice-worker ...`.
    pub(super) fn run_worker(args: &[String]) -> i32 {
        let args = match parse_args(args) {
            Ok(args) => args,
            Err(message) => {
                eprintln!("rally voice worker: {message}");
                eprintln!(
                    "usage: rally {WORKER_ARG} <model-id> <model-path> <auto|en|ar|fr> <threads>"
                );
                return 2;
            }
        };
        match serve(args) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("rally voice worker: {error:#}");
                // Tell the supervisor why, on the bounded protocol line, before
                // exiting: a startup failure then reads as "failed to start"
                // instead of a bare EOF, and a mid-request failure as its cause.
                let _ = respond(&format!("__ERROR__ {}", one_line(&error)));
                1
            }
        }
    }

    fn parse_args(args: &[String]) -> Result<WorkerArgs, String> {
        if args.len() != 4 {
            return Err(format!(
                "expected 4 arguments after {WORKER_ARG}, got {}",
                args.len()
            ));
        }
        let [model, model_path, language, threads] = args else {
            return Err(format!("expected 4 arguments after {WORKER_ARG}"));
        };
        if model.is_empty() {
            return Err("the model id must not be empty".to_string());
        }
        if model_path.is_empty() {
            return Err("the model path must not be empty".to_string());
        }
        if !LANGUAGES.contains(&language.as_str()) {
            return Err(format!(
                "language must be one of {}, got {language:?}",
                LANGUAGES.join(", ")
            ));
        }
        let threads: u32 = threads
            .as_str()
            .parse()
            .map_err(|_| format!("threads must be an integer, got {threads:?}"))?;
        if !(THREADS_MIN..=THREADS_MAX).contains(&threads) {
            return Err(format!(
                "threads must be in {THREADS_MIN}..={THREADS_MAX}, got {threads}"
            ));
        }
        Ok(WorkerArgs {
            model: model.to_string(),
            model_path: model_path.to_string(),
            language: language.to_string(),
            threads: threads as i32,
        })
    }

    fn serve(args: WorkerArgs) -> anyhow::Result<()> {
        let engine = Engine::load(&args)?;
        // Only after the model is loaded: the supervisor treats this line as
        // "the helper is warm and can take requests".
        respond("ready")?;
        let mut reader = BufReader::new(io::stdin().lock());
        loop {
            match read_request_line(&mut reader, REQUEST_LINE_MAX)? {
                RequestLine::Eof => return Ok(()),
                RequestLine::Oversize => respond(&format!(
                    "__ERROR__ request line exceeded {REQUEST_LINE_MAX} bytes"
                ))?,
                RequestLine::Line(bytes) => {
                    let path = match decode_request_path(&bytes) {
                        Ok(path) => path,
                        Err(message) => {
                            respond(&format!("__ERROR__ {message}"))?;
                            continue;
                        }
                    };
                    // An empty line is not a request. A whitespace-only path is
                    // a real (if odd) file name and is preserved.
                    if path.is_empty() {
                        continue;
                    }
                    let answer = match engine.transcribe(Path::new(path)) {
                        Ok(text) => text,
                        Err(error) => format!("__ERROR__ {}", one_line(&error)),
                    };
                    respond(&answer)?;
                }
            }
        }
    }

    /// One warm context, reused by every request; each request gets its own
    /// state and runs without cross-request context.
    struct Engine {
        context: WhisperContext,
        language: String,
        threads: i32,
    }

    impl Engine {
        fn load(args: &WorkerArgs) -> anyhow::Result<Self> {
            let spec = crate::models::model(&args.model)
                .with_context(|| format!("unknown voice model '{}'", args.model))?;
            let path = PathBuf::from(&args.model_path);
            verify_model_file(spec, &path)?;
            // Silence whisper.cpp/GGML logging before the context exists. With
            // no log backend feature this discards the messages entirely.
            whisper_rs::install_logging_hooks();
            let mut context_params = WhisperContextParameters::new();
            context_params.use_gpu(false);
            let context = WhisperContext::new_with_params(&path, context_params)
                .map_err(|error| {
                    anyhow::anyhow!("loading {} with whisper: {error}", path.display())
                })?;
            Ok(Self {
                context,
                language: args.language.clone(),
                threads: args.threads,
            })
        }

        fn transcribe(&self, wav: &Path) -> anyhow::Result<String> {
            let samples = decode_wav(wav)?;
            let mut state = self
                .context
                .create_state()
                .map_err(|error| anyhow::anyhow!("creating the whisper state: {error}"))?;
            let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
            params.set_n_threads(self.threads);
            // Transcribe, never translate; "auto" is whisper's own detection.
            params.set_translate(false);
            params.set_language(if self.language == crate::config::LANGUAGE_AUTO {
                None
            } else {
                Some(self.language.as_str())
            });
            // Stateless requests: no earlier utterance becomes a prompt.
            params.set_no_context(true);
            params.set_no_timestamps(true);
            // Nothing but the protocol may reach stdout/stderr.
            params.set_debug_mode(false);
            params.set_print_special(false);
            params.set_print_progress(false);
            params.set_print_realtime(false);
            params.set_print_timestamps(false);
            state
                .full(params, &samples)
                .map_err(|error| anyhow::anyhow!("whisper inference failed: {error}"))?;
            let mut text = String::new();
            for segment in state.as_iter() {
                // The protocol line is bounded; stop collecting once past it.
                if text.len() > TRANSCRIPT_MAX {
                    break;
                }
                let piece = segment
                    .to_str()
                    .map_err(|error| anyhow::anyhow!("whisper returned invalid UTF-8: {error}"))?;
                if !text.is_empty() {
                    text.push(' ');
                }
                text.push_str(piece);
            }
            let text = normalize_transcript(&text);
            if text.is_empty() {
                anyhow::bail!("no speech was recognized in the recording");
            }
            Ok(truncate_utf8(&text, TRANSCRIPT_MAX).to_string())
        }
    }

    /// Check the explicit model path against the pinned catalog entry.
    ///
    /// The helper is allowed to read the path it was given (the supervisor
    /// resolves it), but it still verifies the exact size and SHA-256, so a
    /// stale or swapped file is refused instead of loaded. Read-only: nothing
    /// is created, repaired or downloaded here.
    fn verify_model_file(spec: &ModelSpec, path: &Path) -> anyhow::Result<()> {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                anyhow::bail!("{}", missing_model(spec, path));
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("reading voice model '{}' at {}", spec.id, path.display())
                });
            }
        };
        if !metadata.is_file() {
            anyhow::bail!("{}", missing_model(spec, path));
        }
        crate::models::verify_path(spec.id, path).with_context(|| {
            format!(
                "voice model '{}' at {} failed its pinned size/SHA-256 check; run \
                 `rally voice download {} --yes` or open /voice in rally",
                spec.id,
                path.display(),
                spec.id
            )
        })?;
        Ok(())
    }

    fn missing_model(spec: &ModelSpec, path: &Path) -> String {
        format!(
            "voice model '{}' is not installed at {}; run `rally voice download {} --yes` or \
             open /voice in rally (nothing is downloaded automatically)",
            spec.id,
            path.display(),
            spec.id
        )
    }

    /// Decode one mono 16 kHz signed-16-bit WAV, bounded by [`MAX_WAV_BYTES`].
    fn decode_wav(path: &Path) -> anyhow::Result<Vec<f32>> {
        let file = std::fs::File::open(path)
            .with_context(|| format!("opening {}", path.display()))?;
        let metadata = file.metadata()?;
        if !metadata.is_file() {
            anyhow::bail!("{} is not a regular file", path.display());
        }
        if metadata.len() > MAX_WAV_BYTES {
            anyhow::bail!(
                "{} is {} bytes, over the {MAX_WAV_BYTES}-byte WAV limit",
                path.display(),
                metadata.len()
            );
        }
        let mut reader = hound::WavReader::new(BufReader::new(file))
            .with_context(|| format!("reading {} as WAV", path.display()))?;
        let spec = reader.spec();
        if spec.channels != 1 {
            anyhow::bail!(
                "{} has {} channels, expected mono",
                path.display(),
                spec.channels
            );
        }
        if spec.sample_rate != SAMPLE_RATE {
            anyhow::bail!(
                "{} is {} Hz, expected {SAMPLE_RATE} Hz",
                path.display(),
                spec.sample_rate
            );
        }
        if spec.sample_format != hound::SampleFormat::Int || spec.bits_per_sample != 16 {
            anyhow::bail!(
                "{} is {}-bit {:?}, expected signed 16-bit PCM",
                path.display(),
                spec.bits_per_sample,
                spec.sample_format
            );
        }
        let capacity = (MAX_WAV_BYTES / 2) as usize;
        let mut samples = Vec::new();
        for sample in reader.samples::<i16>() {
            let sample = sample.with_context(|| format!("reading a sample from {}", path.display()))?;
            if samples.len() == capacity {
                anyhow::bail!("{} holds more audio than the WAV limit", path.display());
            }
            samples.push(sample);
        }
        if samples.is_empty() {
            anyhow::bail!("{} contains no audio samples", path.display());
        }
        Ok(samples
            .into_iter()
            .map(|sample| sample as f32 / 32_768.0)
            .collect())
    }

    enum RequestLine {
        Line(Vec<u8>),
        Oversize,
        Eof,
    }

    /// Read one bounded line; an oversized line is drained so the next request
    /// starts on a line boundary.
    fn read_request_line(reader: &mut impl BufRead, limit: usize) -> io::Result<RequestLine> {
        let mut line = Vec::new();
        let read = reader
            .by_ref()
            .take(limit as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(RequestLine::Eof);
        }
        if line.len() > limit {
            if !line.ends_with(b"\n") {
                loop {
                    let mut discard = Vec::new();
                    let read = reader
                        .by_ref()
                        .take(8 * 1024)
                        .read_until(b'\n', &mut discard)?;
                    if read == 0 || discard.ends_with(b"\n") {
                        break;
                    }
                }
            }
            return Ok(RequestLine::Oversize);
        }
        Ok(RequestLine::Line(line))
    }

    /// Strip only the protocol line ending. Everything else in the path,
    /// including leading and trailing spaces, is kept byte for byte.
    fn path_bytes(line: &[u8]) -> &[u8] {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        line.strip_suffix(b"\r").unwrap_or(line)
    }

    /// Decode one request path.
    ///
    /// Invalid UTF-8 is an error, never replaced: a lossy decode could name a
    /// different file than the sender meant. The supervisor only sends UTF-8
    /// paths (`Path::display`), so this is a protocol violation, not a path.
    fn decode_request_path(line: &[u8]) -> Result<&str, &'static str> {
        std::str::from_utf8(path_bytes(line)).map_err(|_| "request path is not valid UTF-8")
    }

    /// Write one protocol line and flush it. A dead supervisor is a clean exit.
    fn respond(line: &str) -> anyhow::Result<()> {
        let mut stdout = io::stdout().lock();
        match writeln!(stdout, "{line}").and_then(|()| stdout.flush()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            Err(error) => Err(error).context("writing to the native STT helper stdout"),
        }
    }

    /// One line, collapsed whitespace: segments may carry newlines and runs of
    /// spaces, and the protocol is one line per answer.
    fn normalize_transcript(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn one_line(error: &anyhow::Error) -> String {
        let text = format!("{error:#}");
        let text = normalize_transcript(&text);
        truncate_utf8(&text, ERROR_MAX).to_string()
    }

    fn truncate_utf8(text: &str, limit: usize) -> &str {
        if text.len() <= limit {
            return text;
        }
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        &text[..end]
    }

    #[cfg(test)]
    mod tests {
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicU64, Ordering};

        use super::*;

        static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(1);

        fn scratch(tag: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "rally-native-{tag}-{}-{}",
                std::process::id(),
                NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn wav(path: &Path, spec: hound::WavSpec, samples: impl IntoIterator<Item = i16>) {
            let mut writer = hound::WavWriter::create(path, spec).unwrap();
            for sample in samples {
                writer.write_sample(sample).unwrap();
            }
            writer.finalize().unwrap();
        }

        fn mono() -> hound::WavSpec {
            hound::WavSpec {
                channels: 1,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            }
        }

        #[test]
        fn a_mono_16k_wav_is_decoded_to_floats() {
            let dir = scratch("wav-ok");
            let path = dir.join("ok.wav");
            wav(&path, mono(), [0i16, 16_384, -32_768]);
            let samples = decode_wav(&path).unwrap();
            assert_eq!(samples.len(), 3);
            assert_eq!(samples[0], 0.0);
            assert_eq!(samples[1], 0.5);
            assert_eq!(samples[2], -1.0);
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_non_wav_file_is_rejected() {
            let dir = scratch("wav-bad");
            let path = dir.join("bad.wav");
            std::fs::write(&path, b"this is not a wav file").unwrap();
            let error = decode_wav(&path).unwrap_err().to_string();
            assert!(error.contains("WAV"), "{error}");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn the_wav_shape_must_be_mono_16k_s16() {
            let dir = scratch("wav-shape");

            let stereo = hound::WavSpec {
                channels: 2,
                ..mono()
            };
            let path = dir.join("stereo.wav");
            wav(&path, stereo, [1i16, 2, 3, 4]);
            let error = decode_wav(&path).unwrap_err().to_string();
            assert!(error.contains("mono"), "{error}");

            let slow = hound::WavSpec {
                sample_rate: 8_000,
                ..mono()
            };
            let path = dir.join("slow.wav");
            wav(&path, slow, [1i16, 2, 3, 4]);
            let error = decode_wav(&path).unwrap_err().to_string();
            assert!(error.contains("16000"), "{error}");

            let eight_bit = hound::WavSpec {
                bits_per_sample: 8,
                ..mono()
            };
            let path = dir.join("eight-bit.wav");
            let mut writer = hound::WavWriter::create(&path, eight_bit).unwrap();
            for sample in [1i8, 2, 3, 4] {
                writer.write_sample(sample).unwrap();
            }
            writer.finalize().unwrap();
            let error = decode_wav(&path).unwrap_err().to_string();
            assert!(error.contains("16-bit"), "{error}");

            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn an_oversized_file_is_rejected_before_decoding() {
            let dir = scratch("wav-huge");
            let path = dir.join("huge.wav");
            let file = std::fs::File::create(&path).unwrap();
            file.set_len(MAX_WAV_BYTES + 1).unwrap();
            drop(file);
            let error = decode_wav(&path).unwrap_err().to_string();
            assert!(error.contains("WAV limit"), "{error}");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_missing_model_is_reported_and_never_created() {
            let dir = scratch("model-missing");
            let path = dir.join("ggml-base.bin");
            let spec = crate::models::model("base").unwrap();
            let error = verify_model_file(spec, &path).unwrap_err().to_string();
            assert!(error.contains("rally voice download base --yes"), "{error}");
            assert!(error.contains("/voice"), "{error}");
            assert!(!path.exists(), "the helper must never download a model");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_model_file_that_does_not_match_the_pinned_digest_is_rejected() {
            let dir = scratch("model-wrong");
            let path = dir.join("ggml-base.bin");
            std::fs::write(&path, b"not the pinned weights").unwrap();
            let spec = crate::models::model("base").unwrap();
            let error = verify_model_file(spec, &path).unwrap_err().to_string();
            assert!(error.contains("base"), "{error}");
            let _ = std::fs::remove_dir_all(dir);
        }

        #[test]
        fn a_transcript_is_one_line_with_collapsed_whitespace() {
            assert_eq!(
                normalize_transcript("  salam\n3likoum\tالدارجة \u{2028}mixed  "),
                "salam 3likoum الدارجة mixed"
            );
        }

        #[test]
        fn only_the_line_ending_is_stripped_from_a_request_path() {
            assert_eq!(
                decode_request_path(b"/tmp/voice.wav\n").unwrap(),
                "/tmp/voice.wav"
            );
            assert_eq!(
                decode_request_path(b"/tmp/voice.wav\r\n").unwrap(),
                "/tmp/voice.wav"
            );
            assert_eq!(
                decode_request_path(b"/tmp/voice.wav\r").unwrap(),
                "/tmp/voice.wav"
            );
            // Leading/trailing spaces are part of the file name.
            assert_eq!(
                decode_request_path(b"  /tmp/my recording .wav  \r\n").unwrap(),
                "  /tmp/my recording .wav  "
            );
            // Only the line ending is removed; an interior CR stays.
            assert_eq!(
                decode_request_path(b"/tmp/a\rb.wav\n").unwrap(),
                "/tmp/a\rb.wav"
            );
            assert_eq!(decode_request_path(b"\n").unwrap(), "");
            // A final line without a newline is still a path.
            assert_eq!(
                decode_request_path(b"/tmp/partial.wav").unwrap(),
                "/tmp/partial.wav"
            );
        }

        #[test]
        fn an_invalid_utf8_request_path_is_rejected_not_replaced() {
            let error = decode_request_path(b"/tmp/\xFF.wav\n").unwrap_err();
            assert!(error.contains("UTF-8"), "{error}");
        }

        #[test]
        fn a_bounded_request_reader_keeps_lines_and_resynchronizes() {
            let data = format!("{}\n/tmp/ok.wav\n", "a".repeat(100)).into_bytes();
            let mut input = &data[..];
            match read_request_line(&mut input, 64).unwrap() {
                RequestLine::Oversize => {}
                _ => panic!("the oversized line must be rejected"),
            }
            match read_request_line(&mut input, 64).unwrap() {
                RequestLine::Line(line) => assert_eq!(line, b"/tmp/ok.wav\n".to_vec()),
                _ => panic!("the reader must resynchronize on the next line"),
            }
            match read_request_line(&mut input, 64).unwrap() {
                RequestLine::Eof => {}
                _ => panic!("the input is exhausted"),
            }
        }

        #[test]
        fn a_long_transcript_is_truncated_on_a_char_boundary() {
            let text = "é".repeat(4);
            let truncated = truncate_utf8(&text, 5);
            assert_eq!(truncated, "éé");
        }
    }
}
