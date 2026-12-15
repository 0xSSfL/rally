//! One place for the desktop shell's diagnostics.
//!
//! A crash or a frozen window is hard to explain after the fact, so every
//! interesting event is appended to `$XDG_STATE_HOME/rally/desktop.log` (or
//! `~/.local/state/rally/desktop.log`) with a timestamp: startup, panics,
//! browser/MCP failures, frontend JS errors forwarded from the webview, and a
//! watchdog line when the main webview stops answering. The same lines still
//! go to stderr, so a terminal launch keeps showing them live.
//!
//! The file is capped: past [`MAX_BYTES`] it is rotated to `desktop.log.1`. A
//! log that can grow without bound is its own outage.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

/// Rotate past this size (one previous file is kept).
const MAX_BYTES: u64 = 2 * 1024 * 1024;

static LOG: OnceLock<Mutex<LogFile>> = OnceLock::new();

struct LogFile {
    path: std::path::PathBuf,
    file: Option<std::fs::File>,
}

/// `$XDG_STATE_HOME/rally` or `~/.local/state/rally` - rally's own state dir.
fn state_dir() -> Option<std::path::PathBuf> {
    if let Ok(dir) = std::env::var("XDG_STATE_HOME") {
        if !dir.is_empty() {
            return Some(std::path::PathBuf::from(dir).join("rally"));
        }
    }
    std::env::var("HOME")
        .ok()
        .map(|home| std::path::PathBuf::from(home).join(".local/state/rally"))
}

/// UTC `YYYY-MM-DDTHH:MM:SS` without pulling in a time crate.
fn timestamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = now / 86_400;
    let seconds = now % 86_400;
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
}

/// Open the log once and write a session banner.
pub fn init() {
    LOG.get_or_init(|| {
        let Some(dir) = state_dir() else {
            return Mutex::new(LogFile {
                path: std::path::PathBuf::new(),
                file: None,
            });
        };
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("desktop.log");
        rotate(&path);
        let file = OpenOptions::new().create(true).append(true).open(&path).ok();
        Mutex::new(LogFile { path, file })
    });
    write(
        "info",
        "desktop",
        &format!(
            "--- rally desktop {} starting (pid {}) ---",
            env!("CARGO_PKG_VERSION"),
            std::process::id()
        ),
    );
    install_panic_hook();
}

fn rotate(path: &std::path::Path) {
    let too_big = fs::metadata(path).map(|meta| meta.len() > MAX_BYTES).unwrap_or(false);
    if too_big {
        let _ = fs::rename(path, path.with_extension("log.1"));
    }
}

/// Append one timestamped line; never panics (logging must not break the app).
pub fn write(level: &str, target: &str, message: &str) {
    let line = format!("{} {level:<5} {target}: {message}\n", timestamp());
    eprint!("{line}");
    let Some(log) = LOG.get() else {
        return;
    };
    let Ok(mut log) = log.lock() else {
        return;
    };
    let Some(file) = log.file.as_mut() else {
        return;
    };
    if file.metadata().map(|meta| meta.len() > MAX_BYTES).unwrap_or(false) {
        log.file = None;
        rotate(&log.path);
        if let Ok(next) = OpenOptions::new().create(true).append(true).open(&log.path) {
            log.file = Some(next);
        }
        return;
    }
    let _ = file.write_all(line.as_bytes());
    let _ = file.flush();
}

/// A panic is the one line we always want on disk, with where it happened.
fn install_panic_hook() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let location = info
                .location()
                .map(|location| format!("{}:{}", location.file(), location.line()))
                .unwrap_or_else(|| "unknown location".into());
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .map(|value| (*value).to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            write("panic", &location, &message);
            previous(info);
        }));
    });
}

/// Log a line from the frontend. Unknown levels and targets are clamped, so
/// the log stays greppable by subsystem (`terminal`, `browser`, `mcp`, …).
#[tauri::command]
pub fn log_event(level: String, message: String, target: Option<String>) {
    let level = match level.as_str() {
        "error" | "warn" | "info" | "debug" | "panic" => level.as_str(),
        _ => "info",
    };
    let target = match target.as_deref() {
        Some("terminal" | "browser" | "mcp" | "panel" | "api" | "router" | "webview") => {
            target.as_deref().unwrap_or_default()
        }
        _ => "webview",
    };
    // A runaway page can spam; one line per event is enough.
    let message: String = message.chars().take(4000).collect();
    write(level, target, &message);
}

/// Watch the main webview for stalls: a window that stops answering a
/// one-line evaluation for half a minute is usually stuck, and that is worth a
/// log line even though the page cannot report it itself.
pub fn spawn_watchdog(app: tauri::AppHandle) {
    use tauri::Manager;
    std::thread::spawn(move || {
        let mut unresponsive_since: Option<std::time::Instant> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(15));
            let Some(view) = app.get_webview("main") else {
                continue;
            };
            let (sender, receiver) = std::sync::mpsc::channel();
            let sender = Mutex::new(Some(sender));
            let queued = app.run_on_main_thread(move || {
                let _ = view.eval_with_callback("1 + 1", move |_| {
                    if let Ok(mut sender) = sender.lock() {
                        if let Some(sender) = sender.take() {
                            let _ = sender.send(());
                        }
                    }
                });
            });
            let answered = queued.is_ok()
                && receiver
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .is_ok();
            match (answered, unresponsive_since) {
                (true, Some(since)) => {
                    write(
                        "warn",
                        "watchdog",
                        &format!("webview answered again after {}s", since.elapsed().as_secs()),
                    );
                    unresponsive_since = None;
                }
                (false, None) => {
                    unresponsive_since = Some(std::time::Instant::now());
                    write("error", "watchdog", "webview is not answering (possible hang)");
                }
                (false, Some(_)) => {}
                (true, None) => {}
            }
        }
    });
}
