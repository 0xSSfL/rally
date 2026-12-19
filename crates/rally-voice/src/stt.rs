//! The warm speech-to-text worker: one Python process reused by every session.
//!
//! Protocol: the worker prints `ready` on stdout once the model is loaded. Each
//! request is one WAV path line on stdin; each answer is one transcript line on
//! stdout. A line starting with `__ERROR__` is a failure.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, MutexGuard};

use anyhow::Context;

use crate::config::Config;

/// A lazily spawned, kept-warm STT worker.
pub struct SttWorker {
    config: Config,
    state: Mutex<Option<Worker>>,
}

struct Worker {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl SttWorker {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            state: Mutex::new(None),
        }
    }

    /// Start the worker if it is not running, preloading the model.
    pub fn ensure(&self) -> anyhow::Result<()> {
        let mut state = self.lock();
        let running = match state.as_mut() {
            Some(worker) => matches!(worker.child.try_wait(), Ok(None)),
            None => false,
        };
        if running {
            return Ok(());
        }
        // Either there was no worker or it exited: replace it.
        *state = Some(self.spawn()?);
        Ok(())
    }

    /// Transcribe one WAV file, respawning the worker once if it died.
    pub fn transcribe(&self, wav: &Path) -> anyhow::Result<String> {
        let mut state = self.lock();
        let mut last_error = None;
        for _ in 0..2 {
            if state.is_none() {
                match self.spawn() {
                    Ok(worker) => *state = Some(worker),
                    Err(error) => {
                        last_error = Some(error);
                        continue;
                    }
                }
            }
            let result = state.as_mut().expect("worker present").request(wav);
            match result {
                Ok(text) => return Ok(text),
                Err(error) => {
                    tracing::warn!(
                        target: "rally_voice::stt",
                        %error,
                        "STT worker request failed; respawning"
                    );
                    *state = None;
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("STT worker unavailable")))
    }

    fn lock(&self) -> MutexGuard<'_, Option<Worker>> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn spawn(&self) -> anyhow::Result<Worker> {
        let dir = self.config.voice_dir();
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let log = dir.join("stt.log");
        let stderr = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .with_context(|| format!("opening {}", log.display()))?;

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

        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()
            .with_context(|| {
                format!(
                    "spawning {} -m voice_agent.stt_worker",
                    self.config.python.display()
                )
            })?;
        let stdin = child.stdin.take().context("STT worker stdin")?;
        let stdout = child.stdout.take().context("STT worker stdout")?;
        let mut worker = Worker {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        };
        worker.wait_ready()?;
        Ok(worker)
    }
}

impl Worker {
    fn wait_ready(&mut self) -> anyhow::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            if self.stdout.read_line(&mut line)? == 0 {
                anyhow::bail!("STT worker exited before it was ready");
            }
            let trimmed = line.trim();
            if trimmed == "ready" {
                return Ok(());
            }
            if let Some(message) = trimmed.strip_prefix("__ERROR__") {
                anyhow::bail!("STT worker failed to start:{message}");
            }
            tracing::debug!(
                target: "rally_voice::stt",
                line = trimmed,
                "STT worker startup output"
            );
        }
    }

    fn request(&mut self, wav: &Path) -> anyhow::Result<String> {
        writeln!(self.stdin, "{}", wav.display())?;
        self.stdin.flush()?;
        let mut line = String::new();
        if self.stdout.read_line(&mut line)? == 0 {
            anyhow::bail!("STT worker exited");
        }
        let trimmed = line.trim();
        if let Some(message) = trimmed.strip_prefix("__ERROR__") {
            anyhow::bail!("STT error:{message}");
        }
        Ok(trimmed.to_string())
    }
}
