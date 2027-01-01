#![allow(dead_code)]
//! Shared helpers: run the built binary with isolated XDG directories.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

pub mod releases;

/// A shell that works regardless of `HOME`: the first of the usual system shells, else the inherited `SHELL`.
fn system_shell() -> String {
    let candidates: &[&str] = if cfg!(windows) { &[] } else { &["/bin/bash", "/usr/bin/bash", "/bin/sh"] };
    for candidate in candidates {
        if std::fs::metadata(candidate).is_ok_and(|m| m.is_file()) {
            return (*candidate).to_string();
        }
    }
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
}

pub struct Env {
    pub root: tempfile::TempDir,
    /// `root` canonicalized. The Windows temporary directory can have short (8.3) names (`RUNNER~1`), and Git and
    /// the snapshot store name a repository by its long, real path, so the commands run in that.
    base: PathBuf,
}

impl Env {
    pub fn new() -> Env {
        let root = tempfile::tempdir().unwrap();
        for d in ["home", "data", "config", "state", "cache", "work"] {
            std::fs::create_dir_all(root.path().join(d)).unwrap();
        }
        let base = rally_util::fs::canonicalize(root.path()).unwrap();
        Env { root, base }
    }

    pub fn path(&self, p: &str) -> PathBuf {
        self.base.join(p)
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rally"));
        c.args(args)
            .current_dir(self.path("work"))
            .env("HOME", self.path("home"))
            .env("USERPROFILE", self.path("home"))
            .env("XDG_DATA_HOME", self.path("data"))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("XDG_CACHE_HOME", self.path("cache"))
            .env("PWD", self.path("work"))
            // `HOME` is a temporary directory here, so a `SHELL` that resolves its binary relative to `HOME` (a
            // wrapper script such as `~/.local/bin/zsh`) would fail to start. Tests get a plain system shell.
            .env("SHELL", system_shell())
            .env("RALLY_WORKSPACE_TRUST", "1") // fixtures author their own project config
            .env("RALLY_DISABLE_MODELS_FETCH", "1")
            .env("RALLY_DISABLE_AUTOUPDATE", "1")
            // Test-only: the local model discovery plugins ask a dead port, never a real LM Studio, Ollama or vLLM.
            .env("RALLY_TEST_LOCAL_PROVIDER_ORIGIN", "http://127.0.0.1:9")
            .env_remove("RALLY_TEST_HOME")
            .env_remove("OPENCODE_TEST_HOME")
            .env_remove("OPENCODE_CONFIG_DIR")
            .env_remove("RALLY_PASSWORD")
            .env_remove("RALLY_SERVER_PASSWORD")
            .env_remove("OPENCODE_PASSWORD")
            .env_remove("OPENCODE_SERVER_PASSWORD")
            .env_remove("TMPDIR")
            .env_remove("NO_COLOR")
            .env_remove("RALLY_PRINT_LOGS")
            .env_remove("OPENCODE_PRINT_LOGS")
            .stdin(std::process::Stdio::null());
        c
    }

    pub fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
}

/// Output text with `\n` line ends: the CLI ends its lines with `os.EOL`, which is `\r\n` on Windows.
pub fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

pub fn exists(p: &Path) -> bool {
    p.exists()
}

/// What `rally --version` prints: the rally build (`RALLY_BUILD_VERSION`, always set by build.rs unless set empty) and
/// the upstream version it reports compatibility with.
pub fn version_line() -> String {
    match option_env!("RALLY_BUILD_VERSION") {
        Some(build) if !build.is_empty() => format!("rally v{build} (upstream {})\n", env!("CARGO_PKG_VERSION")),
        _ => format!("rally v{}\n", env!("CARGO_PKG_VERSION")),
    }
}
