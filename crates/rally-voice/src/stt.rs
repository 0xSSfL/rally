//! The warm speech-to-text worker: one process reused by every session.
//!
//! Protocol: the worker prints `ready` on stdout once the model is loaded. Each
//! request is one WAV path line on stdin; each answer is one transcript line on
//! stdout. A line starting with `__ERROR__` is a failure.
//!
//! Every wait is bounded. Waiting for the worker lock and one request share
//! the transcription deadline, becoming ready has the startup deadline, and
//! shutting the process down has a fixed bound; reads are sliced small enough
//! that a cancel flag is noticed promptly. A worker that misses its deadline
//! (or whose request was cancelled) is killed and reaped; the next recording
//! starts a fresh one. A hung worker process can therefore never block the UI or
//! `Drop` indefinitely.
//!
//! The worker's stderr is drained without a thread into a private `stt.log`
//! (0600) with a hard byte budget per worker: past it the worker blocks on its
//! own stderr instead of growing the log, and its request deadline kills it.
//! rally never logs audio or transcripts itself; what the external worker
//! writes to its own stderr is captured there, private and capped.
//!
//! The native backend (`voice.backend: "native"`, the default) runs
//! whisper.cpp inside this same executable started as a warm helper; the
//! external Python worker is the explicit compatibility backend. Both speak
//! the same line protocol, so [`SttWorker`]'s public surface and the session
//! code above it do not change with the backend.
//!
//! `voice.idleTimeoutMs` is honoured by a small reaper thread started only
//! after a worker exists: a positive value releases the process after that much
//! idleness, and 0 (the default) keeps it warm for the life of the service.

#[cfg(unix)]
mod worker {
    use std::fs::{File, OpenOptions};
    use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
    use std::time::{Duration, Instant};

    use anyhow::Context;

    use crate::config::{Backend, Config};

    /// How long one socket read or write may block before the deadline and the
    /// cancel flag are checked again.
    const IO_SLICE: Duration = Duration::from_millis(50);
    /// How often a busy worker mutex is retried.
    const LOCK_SLICE: Duration = Duration::from_millis(10);
    /// Upper bound on killing and reaping a worker (timeouts, replacement, Drop).
    const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
    /// Longest startup line accepted from the worker.
    const STARTUP_LINE_MAX: usize = 8 * 1024;
    /// Longest transcript line accepted from the worker.
    const TRANSCRIPT_LINE_MAX: usize = 1024 * 1024;
    /// Longest error text copied from the worker into a rally error.
    const ERROR_TEXT_MAX: usize = 4 * 1024;
    /// `stt.log` is truncated once it grows past this.
    const LOG_MAX_BYTES: u64 = 1024 * 1024;
    /// Startup lines are logged at debug level, truncated to this.
    const STARTUP_LOG_MAX: usize = 512;
    /// Longest WAV path accepted by the one-line request protocol.
    const WAV_PATH_MAX: usize = 4096;
    /// How long one stderr read may block before the drain moves on.
    const STDERR_READ_SLICE: Duration = Duration::from_millis(1);
    /// Bytes of worker stderr moved into the log per read-loop turn.
    const STDERR_DRAIN_MAX: usize = 64 * 1024;

    /// A lazily spawned, kept-warm STT worker.
    pub struct SttWorker {
        config: Config,
        // Arc so the idle reaper can watch the worker through a Weak without
        // keeping the SttWorker (or its Python process) alive.
        state: Arc<Mutex<Option<Worker>>>,
        // At most one reaper thread exists at a time.
        reaper: Arc<AtomicBool>,
    }

    struct Worker {
        child: Child,
        stdin: UnixStream,
        stdout: BufReader<UnixStream>,
        stderr: UnixStream,
        log: File,
        log_written: u64,
        log_budget: u64,
        last_used: Instant,
    }

    impl SttWorker {
        pub fn new(config: Config) -> Self {
            Self {
                config,
                state: Arc::new(Mutex::new(None)),
                reaper: Arc::new(AtomicBool::new(false)),
            }
        }

        /// Start the worker if it is not running, preloading the model.
        pub fn ensure(&self) -> anyhow::Result<()> {
            let deadline = Instant::now() + self.startup_timeout();
            let mut state = self.lock_until(deadline, None)?;
            self.ensure_locked(&mut state, deadline, None)
        }

        /// Check that the configured backend can start, without spawning it.
        ///
        /// For the native backend this proves the engine was compiled in and
        /// the pinned model file is present, so [`crate::Service::start`] can
        /// report an actionable `/voice` hint before the microphone opens.
        /// Read-only: it never downloads or repairs a model.
        pub fn preflight(&self) -> anyhow::Result<()> {
            if self.config.backend == Backend::Native {
                self.native_model()?;
            }
            Ok(())
        }

        /// Transcribe one WAV file.
        pub fn transcribe(&self, wav: &Path) -> anyhow::Result<String> {
            self.transcribe_inner(wav, None)
        }

        /// Transcribe one WAV file, giving up promptly once `cancel` is set.
        ///
        /// The worker is killed and reaped when a request is cancelled, so the
        /// next recording starts from a clean process.
        pub fn transcribe_cancellable(
            &self,
            wav: &Path,
            cancel: &AtomicBool,
        ) -> anyhow::Result<String> {
            self.transcribe_inner(wav, Some(cancel))
        }

        /// Kill the warm worker and wait for it (bounded). The next call restarts it.
        pub fn shutdown(&self) {
            let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
            if let Ok(mut state) = self.lock_until(deadline, None) {
                if let Some(mut worker) = state.take() {
                    worker.shutdown_until(deadline);
                }
            }
        }

        fn transcribe_inner(
            &self,
            wav: &Path,
            cancel: Option<&AtomicBool>,
        ) -> anyhow::Result<String> {
            check_wav_path(wav)?;
            // One budget for waiting on the lock and the request itself, so a
            // queued transcription cannot double the documented timeout.
            let request_deadline = Instant::now() + self.transcription_timeout();
            let mut state = self.lock_until(request_deadline, cancel)?;
            let startup_deadline = Instant::now() + self.startup_timeout();
            self.ensure_locked(&mut state, startup_deadline, cancel)?;
            let result = state
                .as_mut()
                .expect("ensure_locked leaves a worker")
                .request(wav, request_deadline, cancel);
            match result {
                Ok(text) => {
                    if let Some(worker) = state.as_mut() {
                        worker.last_used = Instant::now();
                    }
                    Ok(text)
                }
                // Whatever failed, the process is no longer trusted; dropping
                // it kills and reaps it (bounded), and the next request respawns.
                Err(error) => {
                    let _ = state.take();
                    Err(error)
                }
            }
        }

        /// Keep the current worker only if it is alive and not idle-expired.
        fn ensure_locked(
            &self,
            state: &mut Option<Worker>,
            deadline: Instant,
            cancel: Option<&AtomicBool>,
        ) -> anyhow::Result<()> {
            let keep = match state.as_mut() {
                Some(worker) => worker.is_alive() && !self.idle_expired(worker),
                None => false,
            };
            if keep {
                return Ok(());
            }
            let _ = state.take();
            check_cancel(cancel)?;
            *state = Some(self.spawn(deadline, cancel)?);
            Ok(())
        }

        fn idle_expired(&self, worker: &Worker) -> bool {
            self.config.idle_timeout_ms > 0
                && worker.idle_for() >= Duration::from_millis(self.config.idle_timeout_ms)
        }

        /// Release the warm worker once it has been idle long enough.
        ///
        /// Only started when `voice.idleTimeoutMs` is non-zero, after a worker
        /// actually spawned (so an unused service still starts no thread). One
        /// thread watches the worker through a `Weak` for the life of the
        /// `SttWorker`: it never keeps the worker alive, holds the lock only for
        /// a non-blocking check, and exits by itself once the `SttWorker` is
        /// gone. 0 (the default) starts nothing and keeps the worker warm.
        fn start_reaper(&self) {
            if self.config.idle_timeout_ms == 0 || self.reaper.swap(true, Ordering::SeqCst) {
                return;
            }
            let idle = Duration::from_millis(self.config.idle_timeout_ms);
            let slice = (idle / 4).clamp(Duration::from_millis(25), Duration::from_secs(1));
            let state = Arc::downgrade(&self.state);
            let spawned = std::thread::Builder::new()
                .name("rally-voice-stt-reaper".to_string())
                .spawn(move || {
                    loop {
                        std::thread::sleep(slice);
                        let Some(state) = state.upgrade() else {
                            return;
                        };
                        let released = match state.try_lock() {
                            Ok(mut guard) => {
                                let idle_now = guard
                                    .as_ref()
                                    .is_some_and(|worker| worker.idle_for() >= idle);
                                if idle_now { guard.take() } else { None }
                            }
                            Err(TryLockError::Poisoned(poisoned)) => {
                                let mut guard = poisoned.into_inner();
                                guard.take()
                            }
                            // A request is running: the worker is not idle.
                            Err(TryLockError::WouldBlock) => None,
                        };
                        drop(state);
                        // Shut the process down outside the lock.
                        drop(released);
                    }
                });
            if spawned.is_err() {
                self.reaper.store(false, Ordering::SeqCst);
            }
        }

        fn startup_timeout(&self) -> Duration {
            Duration::from_millis(self.config.startup_timeout_ms.max(1))
        }

        fn transcription_timeout(&self) -> Duration {
            Duration::from_millis(self.config.transcription_timeout_ms.max(1))
        }

        /// Take the worker lock, but never for longer than `deadline`.
        fn lock_until(
            &self,
            deadline: Instant,
            cancel: Option<&AtomicBool>,
        ) -> anyhow::Result<MutexGuard<'_, Option<Worker>>> {
            loop {
                check_cancel(cancel)?;
                match self.state.try_lock() {
                    Ok(guard) => return Ok(guard),
                    Err(TryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
                    Err(TryLockError::WouldBlock) => {
                        let now = Instant::now();
                        if now >= deadline {
                            anyhow::bail!(
                                "timed out waiting for the STT worker: another transcription is still running"
                            );
                        }
                        std::thread::sleep(LOCK_SLICE.min(deadline - now));
                    }
                }
            }
        }

        fn spawn(
            &self,
            deadline: Instant,
            cancel: Option<&AtomicBool>,
        ) -> anyhow::Result<Worker> {
            check_cancel(cancel)?;
            // Resolve the command first: a missing model or an unavailable
            // engine fails here, before a log file or a process is created.
            let mut command = self.command()?;
            let dir = self.config.voice_dir();
            std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
            let log_path = dir.join("stt.log");
            bound_log(&log_path);
            let log = open_private_log(&log_path)?;
            let existing = std::fs::metadata(&log_path)
                .map(|metadata| metadata.len())
                .unwrap_or(0);
            let log_budget = LOG_MAX_BYTES.saturating_sub(existing);
            let diagnostics = self.diagnostics();
            let hint = self.start_hint();

            // A socket pair (instead of a pipe) gives both ends a timeout, so a
            // read or write can never block past the deadline and no reader
            // thread has to be leaked to enforce it. stderr is a socket too, so
            // it can be drained without blocking instead of being an unbounded
            // file the worker writes to directly.
            let (stdin, child_stdin) =
                UnixStream::pair().context("creating the STT worker stdin socket")?;
            let (child_stdout, stdout) =
                UnixStream::pair().context("creating the STT worker stdout socket")?;
            let (child_stderr, stderr) =
                UnixStream::pair().context("creating the STT worker stderr socket")?;
            stdin.set_write_timeout(Some(IO_SLICE))?;
            stdout.set_read_timeout(Some(IO_SLICE))?;
            stderr.set_read_timeout(Some(STDERR_READ_SLICE))?;
            command
                .stdin(Stdio::from(OwnedFd::from(child_stdin)))
                .stdout(Stdio::from(OwnedFd::from(child_stdout)))
                .stderr(Stdio::from(OwnedFd::from(child_stderr)));

            let child = command.spawn().map_err(|error| {
                anyhow::anyhow!(
                    "cannot start the STT worker: {error} ({diagnostics}); {hint}"
                )
            })?;
            // The parent's copies of the child's stdio ends live in `command`;
            // dropping it now means an exiting worker really shows EOF instead
            // of us waiting on our own inherited write end until the deadline.
            drop(command);
            let mut worker = Worker {
                child,
                stdin,
                stdout: BufReader::new(stdout),
                stderr,
                log,
                log_written: 0,
                log_budget,
                last_used: Instant::now(),
            };
            worker.wait_ready(deadline, cancel, &diagnostics, hint)?;
            self.start_reaper();
            Ok(worker)
        }

        /// The command for the configured backend.
        fn command(&self) -> anyhow::Result<Command> {
            match self.config.backend {
                Backend::Python => Ok(self.compat_command()),
                Backend::Native => self.native_command(),
            }
        }

        /// The native helper: this same executable, in its hidden worker mode.
        ///
        /// `current_exe` (not a separate binary) is the default because the
        /// TUI embeds the whole engine in the rally executable.
        fn native_command(&self) -> anyhow::Result<Command> {
            let (spec, model) = self.native_model()?;
            let executable = std::env::current_exe()
                .context("locating the running rally executable for the native STT helper")?;
            let mut command = Command::new(executable);
            command
                .arg(crate::native::WORKER_ARG)
                .arg(spec.id)
                .arg(model)
                .arg(&self.config.language)
                .arg(self.config.threads.to_string());
            Ok(command)
        }

        /// The pinned model this backend will load, checked without hashing.
        ///
        /// A cheap existence check is enough here: the helper verifies size
        /// and SHA-256 itself before loading. `voice.modelDir` is honoured as
        /// an explicit location (the proof corpus lives outside the default
        /// data directory); otherwise the model manager resolves the path,
        /// which is where `/voice` installs models.
        fn native_model(&self) -> anyhow::Result<(&'static crate::models::ModelSpec, PathBuf)> {
            if !crate::native::available() {
                anyhow::bail!(
                    "native speech-to-text is not available in this rally build; rebuild with \
                     the native-stt feature or set voice.backend to \"python\""
                );
            }
            let spec = crate::models::model(&self.config.model).with_context(|| {
                format!("unknown voice model '{}'", self.config.model)
            })?;
            let path = match &self.config.model_dir {
                Some(dir) => dir.join(spec.filename),
                None => crate::models::model_path(spec.id)?,
            };
            if !path.is_file() {
                anyhow::bail!("{}", missing_model(spec.id, &path));
            }
            Ok((spec, path))
        }

        /// What the user can do when starting the worker failed.
        fn start_hint(&self) -> &'static str {
            match self.config.backend {
                Backend::Python => {
                    "set voice.python or RALLY_VOICE_PYTHON to a working interpreter"
                }
                Backend::Native => {
                    "run /voice or `rally voice download <model> --yes` to install the model"
                }
            }
        }

        /// The external Python worker: rally's compatibility backend.
        ///
        /// The native backend speaks the same line protocol from rally's own
        /// helper, so [`SttWorker`]'s API and the supervision in `Worker` are
        /// unchanged by the choice of backend.
        fn compat_command(&self) -> Command {
            let mut command = Command::new(&self.config.python);
            command
                .arg("-m")
                .arg("voice_agent.stt_worker")
                .arg(&self.config.model);
            if let Some(model_dir) = &self.config.model_dir {
                command.arg(model_dir);
            }
            if let Some(source_dir) = &self.config.source_dir {
                command.env("PYTHONPATH", source_dir);
                if let Some(parent) = source_dir
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                {
                    command.current_dir(parent);
                }
            }
            command
        }

        /// Configuration the user can act on, never secrets.
        fn diagnostics(&self) -> String {
            match self.config.backend {
                Backend::Python => format!(
                    "backend=python, python={}, module=voice_agent.stt_worker, model={}, sourceDir={}, modelDir={}, log={}",
                    self.config.python.display(),
                    self.config.model,
                    optional_path(self.config.source_dir.as_deref()),
                    optional_path(self.config.model_dir.as_deref()),
                    self.log_path().display(),
                ),
                Backend::Native => format!(
                    "backend=native, model={}, language={}, threads={}, modelDir={}, log={}",
                    self.config.model,
                    self.config.language,
                    self.config.threads,
                    optional_path(self.config.model_dir.as_deref()),
                    self.log_path().display(),
                ),
            }
        }

        fn log_path(&self) -> PathBuf {
            self.config.voice_dir().join("stt.log")
        }
    }

    impl Drop for SttWorker {
        fn drop(&mut self) {
            // The lock is only ever held by bounded operations, so waiting a
            // little is safe; past the deadline we give up rather than block
            // application shutdown.
            let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
            loop {
                match self.state.try_lock() {
                    Ok(mut state) => {
                        if let Some(mut worker) = state.take() {
                            worker.shutdown_until(deadline);
                        }
                        return;
                    }
                    Err(TryLockError::Poisoned(poisoned)) => {
                        let mut state = poisoned.into_inner();
                        if let Some(mut worker) = state.take() {
                            worker.shutdown_until(deadline);
                        }
                        return;
                    }
                    Err(TryLockError::WouldBlock) => {
                        if Instant::now() >= deadline {
                            return;
                        }
                        std::thread::sleep(LOCK_SLICE);
                    }
                }
            }
        }
    }

    impl Worker {
        fn is_alive(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(None))
        }

        fn idle_for(&self) -> Duration {
            self.last_used.elapsed()
        }

        fn wait_ready(
            &mut self,
            deadline: Instant,
            cancel: Option<&AtomicBool>,
            diagnostics: &str,
            hint: &str,
        ) -> anyhow::Result<()> {
            loop {
                let line = match self.read_line(STARTUP_LINE_MAX, deadline, cancel) {
                    Ok(Some(line)) => line,
                    Ok(None) => anyhow::bail!(
                        "STT worker exited before it was ready ({diagnostics}); {hint}"
                    ),
                    Err(ReadError::Cancelled) => {
                        anyhow::bail!("STT worker startup cancelled ({diagnostics})")
                    }
                    Err(ReadError::Timeout) => anyhow::bail!(
                        "STT worker did not become ready before the startup timeout ({diagnostics})"
                    ),
                    Err(ReadError::Oversize { limit }) => anyhow::bail!(
                        "STT worker startup line exceeded {limit} bytes ({diagnostics})"
                    ),
                    Err(ReadError::Utf8) => anyhow::bail!(
                        "STT worker startup output was not UTF-8 ({diagnostics})"
                    ),
                    Err(ReadError::Io(error)) => return Err(error).with_context(|| {
                        format!("reading STT worker startup output ({diagnostics})")
                    }),
                };
                let trimmed = line.trim();
                if trimmed == "ready" {
                    return Ok(());
                }
                if let Some(message) = trimmed.strip_prefix("__ERROR__") {
                    anyhow::bail!(
                        "STT worker failed to start: {} ({diagnostics})",
                        truncate(message.trim(), ERROR_TEXT_MAX)
                    );
                }
                tracing::debug!(
                    target: "rally_voice::stt",
                    line = %truncate(trimmed, STARTUP_LOG_MAX),
                    "STT worker startup output"
                );
            }
        }

        fn request(
            &mut self,
            wav: &Path,
            deadline: Instant,
            cancel: Option<&AtomicBool>,
        ) -> anyhow::Result<String> {
            let line = format!("{}\n", wav.display());
            write_bounded(&mut self.stdin, line.as_bytes(), deadline, cancel)?;
            loop {
                match self.read_line(TRANSCRIPT_LINE_MAX, deadline, cancel) {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if let Some(message) = trimmed.strip_prefix("__ERROR__") {
                            anyhow::bail!(
                                "STT error: {}",
                                truncate(message.trim(), ERROR_TEXT_MAX)
                            );
                        }
                        if trimmed.is_empty() {
                            // A blank line is not a transcript; keep waiting
                            // within the same deadline.
                            continue;
                        }
                        return Ok(line);
                    }
                    Ok(None) => anyhow::bail!("STT worker exited during transcription"),
                    Err(ReadError::Cancelled) => anyhow::bail!("STT transcription cancelled"),
                    Err(ReadError::Timeout) => anyhow::bail!("STT transcription timed out"),
                    Err(ReadError::Oversize { limit }) => {
                        anyhow::bail!("STT transcript line exceeded {limit} bytes")
                    }
                    Err(ReadError::Utf8) => {
                        anyhow::bail!("STT worker output was not valid UTF-8")
                    }
                    Err(ReadError::Io(error)) => {
                        return Err(error).context("reading the STT transcript");
                    }
                }
            }
        }

        /// Read one worker line, draining stderr in between so a worker that
        /// talks on stderr can never deadlock on a full socket buffer.
        fn read_line(
            &mut self,
            limit: usize,
            deadline: Instant,
            cancel: Option<&AtomicBool>,
        ) -> Result<Option<String>, ReadError> {
            let mut line = Vec::new();
            loop {
                self.drain_stderr();
                if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                    return Err(ReadError::Cancelled);
                }
                let now = Instant::now();
                if now >= deadline {
                    return Err(ReadError::Timeout);
                }
                let slice = IO_SLICE
                    .min(deadline - now)
                    .max(Duration::from_millis(1));
                self.stdout
                    .get_ref()
                    .set_read_timeout(Some(slice))
                    .map_err(ReadError::Io)?;
                let buffer = match self.stdout.fill_buf() {
                    Ok(buffer) => buffer,
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                        ) =>
                    {
                        continue;
                    }
                    Err(error) => return Err(ReadError::Io(error)),
                };
                if buffer.is_empty() {
                    // EOF. A final line without a newline still counts.
                    if line.is_empty() {
                        return Ok(None);
                    }
                    break;
                }
                let mut used = 0;
                let mut newline = false;
                let mut oversize = false;
                for &byte in buffer {
                    used += 1;
                    if byte == b'\n' {
                        newline = true;
                        break;
                    }
                    if line.len() == limit {
                        oversize = true;
                        break;
                    }
                    line.push(byte);
                }
                self.stdout.consume(used);
                if oversize {
                    return Err(ReadError::Oversize { limit });
                }
                if newline {
                    break;
                }
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            String::from_utf8(line).map(Some).map_err(|_| ReadError::Utf8)
        }

        /// Move worker stderr into the log without blocking.
        ///
        /// Stops at the worker's byte budget: the child then blocks on its next
        /// stderr write (backpressure) instead of growing the log, and its
        /// request deadline kills it.
        fn drain_stderr(&mut self) {
            if self.log_written >= self.log_budget {
                return;
            }
            let mut drained = 0usize;
            let mut buffer = [0u8; 8192];
            while drained < STDERR_DRAIN_MAX {
                match self.stderr.read(&mut buffer) {
                    Ok(0) => return,
                    Ok(read) => {
                        let room = (self.log_budget - self.log_written) as usize;
                        let keep = read.min(room);
                        if self.log.write_all(&buffer[..keep]).is_err() {
                            self.log_written = self.log_budget;
                            return;
                        }
                        self.log_written += keep as u64;
                        drained += read;
                        if keep < read || self.log_written >= self.log_budget {
                            return;
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                        ) =>
                    {
                        return;
                    }
                    Err(_) => return,
                }
            }
        }

        /// Kill the worker and wait for it, never past `deadline`.
        fn shutdown_until(&mut self, deadline: Instant) {
            let _ = self.child.kill();
            loop {
                match self.child.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            // SIGKILL was sent; an unkillable process must not
                            // hold the UI or Drop hostage.
                            break;
                        }
                        std::thread::sleep(LOCK_SLICE);
                    }
                }
            }
            // Whatever the worker already wrote to stderr, within the budget.
            self.drain_stderr();
        }
    }

    impl Drop for Worker {
        fn drop(&mut self) {
            // Safety net: every path that discards a worker also gets it here.
            let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
            self.shutdown_until(deadline);
        }
    }

    /// Why a bounded line read stopped early.
    enum ReadError {
        Cancelled,
        Timeout,
        Oversize { limit: usize },
        Utf8,
        Io(std::io::Error),
    }

    /// Write all of `bytes`, retrying short writes until the deadline.
    fn write_bounded(
        stream: &mut UnixStream,
        bytes: &[u8],
        deadline: Instant,
        cancel: Option<&AtomicBool>,
    ) -> anyhow::Result<()> {
        let mut written = 0;
        while written < bytes.len() {
            check_cancel(cancel)?;
            let now = Instant::now();
            if now >= deadline {
                anyhow::bail!("timed out sending the request to the STT worker");
            }
            stream.set_write_timeout(Some(IO_SLICE.min(deadline - now)))?;
            match stream.write(&bytes[written..]) {
                Ok(0) => anyhow::bail!("STT worker closed its input"),
                Ok(count) => written += count,
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error).context("writing to the STT worker"),
            }
        }
        Ok(())
    }

    fn check_cancel(cancel: Option<&AtomicBool>) -> anyhow::Result<()> {
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            anyhow::bail!("STT transcription cancelled");
        }
        Ok(())
    }

    /// The protocol is line based: a path with a line break would desync it,
    /// and an unbounded path would defeat the bounded write.
    fn check_wav_path(wav: &Path) -> anyhow::Result<()> {
        let text = wav.to_string_lossy();
        if text.len() > WAV_PATH_MAX {
            anyhow::bail!(
                "WAV path is {} bytes, over the {}-byte STT protocol limit",
                text.len(),
                WAV_PATH_MAX
            );
        }
        if text.contains('\n') || text.contains('\r') {
            anyhow::bail!(
                "WAV path contains a line break: {:?}",
                truncate(&text, 256)
            );
        }
        Ok(())
    }

    fn optional_path(path: Option<&Path>) -> String {
        path.map_or_else(|| "(unset)".to_string(), |path| path.display().to_string())
    }

    /// The one actionable message for a model that is not on disk.
    fn missing_model(id: &str, path: &Path) -> String {
        format!(
            "voice model '{id}' is not installed at {}; run `rally voice download {id} --yes` or \
             open /voice in rally to install it (nothing is downloaded automatically)",
            path.display()
        )
    }

    /// Keep a worker-supplied message bounded before it reaches a log or error.
    fn truncate(text: &str, limit: usize) -> String {
        if text.len() <= limit {
            return text.to_string();
        }
        let mut end = limit;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &text[..end])
    }

    /// Open the worker log private to the user and keep it bounded.
    fn open_private_log(path: &Path) -> anyhow::Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("opening {}", path.display()))?;
        // `mode` only applies when the file is created; tighten an old file.
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("restricting permissions of {}", path.display()))?;
        Ok(file)
    }

    /// Truncate the log when it outgrew its cap, so restarts cannot grow it forever.
    fn bound_log(path: &Path) {
        if let Ok(metadata) = std::fs::metadata(path)
            && metadata.len() > LOG_MAX_BYTES
            && let Ok(file) = OpenOptions::new().write(true).truncate(true).open(path)
        {
            drop(file);
        }
    }
}

#[cfg(unix)]
pub use worker::SttWorker;

#[cfg(not(unix))]
mod unsupported {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use crate::config::Config;

    /// Placeholder on platforms where the bounded worker transport is not implemented.
    pub struct SttWorker {
        _config: Config,
    }

    impl SttWorker {
        pub fn new(config: Config) -> Self {
            Self { _config: config }
        }

        pub fn ensure(&self) -> anyhow::Result<()> {
            anyhow::bail!("voice STT is not supported on this platform")
        }

        pub fn preflight(&self) -> anyhow::Result<()> {
            anyhow::bail!("voice STT is not supported on this platform")
        }

        pub fn transcribe(&self, _wav: &Path) -> anyhow::Result<String> {
            anyhow::bail!("voice STT is not supported on this platform")
        }

        pub fn transcribe_cancellable(
            &self,
            _wav: &Path,
            _cancel: &AtomicBool,
        ) -> anyhow::Result<String> {
            anyhow::bail!("voice STT is not supported on this platform")
        }

        pub fn shutdown(&self) {}
    }
}

#[cfg(not(unix))]
pub use unsupported::SttWorker;
