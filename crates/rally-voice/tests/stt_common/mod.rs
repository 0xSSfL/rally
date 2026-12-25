//! Shared fixtures for the bounded warm-worker tests.
//!
//! Each integration test binary gets its own process-wide cache directory, so a
//! test binary that runs a single test (see `stt_log.rs`) has an isolated
//! `stt.log`. Tests inside one binary share it; none of them assert on its exact
//! contents.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use rally_voice::Config;

pub const FAKE_WORKER: &str = include_str!("../fixtures/stt_fake/voice_agent/stt_worker.py");

/// Redirect rally's cache (the warm worker's `stt.log` lives there) into a
/// scratch directory, and make the fixture workers emit UTF-8 regardless of
/// locale.
pub fn cache_dir() -> &'static Path {
    static CACHE: OnceLock<PathBuf> = OnceLock::new();
    CACHE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("rally-stt-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create the test cache directory");
        // SAFETY: this runs once, before any test spawns a worker; every test
        // goes through this function first, and nothing else in this test
        // binary reads these variables concurrently. They only redirect
        // rally's own cache directory and Python's output encoding.
        unsafe {
            std::env::set_var("XDG_CACHE_HOME", &dir);
            std::env::set_var("PYTHONIOENCODING", "utf-8");
        }
        dir
    })
}

fn unique_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let dir = std::env::temp_dir().join(format!(
        "rally-stt-{}-{}-{}",
        std::process::id(),
        safe,
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("create the fake worker directory");
    dir
}

fn python_available() -> bool {
    Command::new("python3")
        .arg("-c")
        .arg("import sys")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// True when the caller should skip: the fixture workers are Python modules.
pub fn missing_python() -> bool {
    if python_available() {
        false
    } else {
        eprintln!("skipping: python3 is not available");
        true
    }
}

/// One fake worker installation: the fixture copied into a scratch source
/// directory, plus the scratch directory the worker uses as its model dir.
pub struct Fake {
    pub state: PathBuf,
    pub config: Config,
}

impl Fake {
    pub fn new(mode: &str) -> Self {
        cache_dir();
        let state = unique_dir(mode);
        let source = state.join("src");
        std::fs::create_dir_all(source.join("voice_agent")).expect("create the fake package");
        std::fs::write(source.join("voice_agent/stt_worker.py"), FAKE_WORKER)
            .expect("write the fake worker");

        let mut config = Config::default();
        // These fixtures are real Python modules, but fake workers: the
        // compatibility backend is selected explicitly, never by default.
        config.backend = rally_voice::Backend::Python;
        config.python = PathBuf::from("python3");
        config.source_dir = Some(source);
        config.model = mode.to_string();
        config.model_dir = Some(state.clone());
        config.startup_timeout_ms = 2_000;
        config.transcription_timeout_ms = 2_000;
        config.idle_timeout_ms = 0;
        Self { state, config }
    }

    pub fn worker(&self) -> rally_voice::stt::SttWorker {
        rally_voice::stt::SttWorker::new(self.config.clone())
    }

    /// One line per recorded event, or nothing when the file is absent.
    pub fn lines(&self, name: &str) -> Vec<String> {
        match std::fs::read_to_string(self.state.join(name)) {
            Ok(text) => text.lines().map(str::to_string).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// A dummy WAV path; the fake worker never reads the bytes.
    pub fn wav(&self, name: &str) -> PathBuf {
        let path = self.state.join(name);
        std::fs::write(&path, b"RIFF fake").expect("write the dummy wav");
        path
    }

    pub fn log_path(&self) -> PathBuf {
        cache_dir().join("rally/voice/stt.log")
    }
}

pub fn process_alive(pid: i32) -> bool {
    // /proc is Linux-only; elsewhere the assertion is simply skipped.
    Path::new("/proc").exists() && Path::new(&format!("/proc/{pid}")).exists()
}

pub fn pid(fake: &Fake, index: usize) -> i32 {
    fake.lines("pids")[index]
        .parse()
        .expect("the fake worker records its pid")
}
