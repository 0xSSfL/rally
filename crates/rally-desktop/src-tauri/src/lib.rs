//! Rally Desktop — a thin Tauri shell around the existing rally server.
//!
//! The desktop app is a *frontend*, just like the TUI: all sessions, agents and
//! domain logic live in rally's core crates and are reached through the HTTP
//! API. This crate only owns the native window and tells the webview which
//! server to talk to. Start the backend with `rally serve` (or pass
//! `RALLY_SERVER_URL`); the GUI attaches to it.

use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use tauri::Manager;

mod browser;
mod browser_listeners;
mod browser_mcp;
mod logging;
mod voice;

/// The user's live pywal palette + font, read from `~/.cache/wal/colors.json`.
#[derive(serde::Serialize)]
struct WalTheme {
    background: String,
    foreground: String,
    cursor: String,
    colors: Vec<String>,
    font: String,
}

fn default_palette() -> Vec<String> {
    vec![
        "#151515", "#ff6b6b", "#a9c97c", "#e0c37a", "#7aa2f7", "#bb9af7",
        "#7dcfff", "#e2e2e2", "#4b4b4b", "#ff6b6b", "#a9c97c", "#e0c37a",
        "#7aa2f7", "#bb9af7", "#7dcfff", "#f0f0f0",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

/// `wal_theme` — read by the frontend on launch and whenever the window is
/// refocused, so running `wal -i …` restyles the app without a restart.
#[tauri::command]
fn wal_theme() -> WalTheme {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut palette = default_palette();
    let mut background = "#151515".to_string();
    let mut foreground = "#e2e2e2".to_string();
    let mut cursor = foreground.clone();

    let path = format!("{}/.cache/wal/colors.json", home.trim_end_matches('/'));
    if let Ok(text) = std::fs::read_to_string(&path) {
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
        if let Some(special) = json.get("special") {
            for (key, target) in [
                ("background", &mut background),
                ("foreground", &mut foreground),
                ("cursor", &mut cursor),
            ] {
                if let Some(value) = special.get(key).and_then(|v| v.as_str()) {
                    *target = value.to_string();
                }
            }
        }
        if let Some(colors) = json.get("colors").and_then(|v| v.as_object()) {
            for index in 0..16 {
                let key = format!("color{}", index);
                if let Some(value) = colors.get(&key).and_then(|v| v.as_str()) {
                    palette[index] = value.to_string();
                }
            }
        }
        }
    }

    // Prefer an explicit override, then the user's dwm font, then monospace.
    let font = std::env::var("RALLY_FONT").unwrap_or_else(|_| {
        let config = format!(
            "{}/.config/rally/desktop.json",
            home.trim_end_matches('/')
        );
        std::fs::read_to_string(&config)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|json| json.get("font").and_then(|v| v.as_str()).map(str::to_string))
            .unwrap_or_else(|| "JetBrainsMono Nerd Font, monospace".to_string())
    });

    WalTheme { background, foreground, cursor, colors: palette, font }
}

/// Shared state readable by the frontend via `invoke("server_url")`.
struct ServerState {
    url: String,
}

#[tauri::command]
fn server_url(state: tauri::State<'_, ServerState>) -> String {
    state.url.clone()
}

/// Is anything listening on this port?
fn port_open(port: u16) -> bool {
    ("127.0.0.1", port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut addresses| addresses.next())
        .map(|addr| TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok())
        .unwrap_or(false)
}

/// Explicit `RALLY_SERVER_URL` wins; otherwise probe the ports rally usually
/// binds (`rally serve` defaults to 4096, older builds to 3000). If nothing is
/// running we still return the default URL so the UI can show a clear error.
fn resolve_server_url() -> String {
    if let Ok(url) = std::env::var("RALLY_SERVER_URL") {
        if !url.trim().is_empty() {
            return url.trim().trim_end_matches('/').to_string();
        }
    }

    for port in [4096, 3000] {
        if port_open(port) {
            return format!("http://127.0.0.1:{}", port);
        }
    }

    "http://127.0.0.1:4096".to_string()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Copy text to the system clipboard. WebKitGTK does not always expose the
/// async clipboard API to the page, so the frontend falls back to this.
#[tauri::command]
fn copy_text(text: String) {
    #[cfg(target_os = "linux")]
    {
        if let Some(display) = gtk::gdk::Display::default() {
            if let Some(clipboard) = gtk::Clipboard::default(&display) {
                clipboard.set_text(&text);
                // Keep the contents after the app stops owning the selection.
                clipboard.store();
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = text;
}

/// A desktop notification for work that finished while the window was in the
/// background. Best effort: a missing notification daemon is not an error.
#[tauri::command]
fn notify_desktop(title: String, body: String) {
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("notify-send")
            .args(["--app-name=rally", "--icon=utilities-terminal", &title, &body])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!("display notification {:?} with title {:?}", body, title);
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = (title, body);
}

pub fn run() {
    // Give X11 (dwm) a clean WM_CLASS: "rally" / "Rally" instead of the
    // binary-derived "rally-desktop" / "Rally-desktop", so window rules can
    // match the app like any other desktop app.
    glib::set_prgname(Some("rally"));
    glib::set_application_name("Rally");

    let url = resolve_server_url();
    eprintln!("rally desktop: using server at {url}");

    tauri::Builder::default()
        // Native open-folder dialog; capability-scoped to `dialog:allow-open`
        // on the main webview (see capabilities/default.json).
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            logging::init();
            app.manage(ServerState { url });
            app.manage(browser::BrowserState::default());
            app.manage(voice::VoiceState::default());
            // Let agents drive the visible browser through a loopback MCP
            // server; the entry is added to rally's own config once.
            browser_mcp::register();
            browser_mcp::spawn(app.handle().clone());
            logging::spawn_watchdog(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            server_url,
            wal_theme,
            copy_text,
            notify_desktop,
            logging::log_event,
            browser::browser_open,
            browser::browser_bounds,
            browser::browser_action,
            browser::browser_close,
            browser::browser_agent_control,
            browser::browser_agent_set_enabled,
            browser_listeners::browser_listeners,
            voice::voice_models,
            voice::voice_model_download,
            voice::voice_model_download_cancel,
            voice::voice_model_remove,
            voice::voice_model_select,
            voice::voice_set_language,
            voice::voice_set_auto_send,
            voice::voice_dictation_start,
            voice::voice_dictation_finish,
            voice::voice_dictation_cancel,
        ])
        .run(tauri::generate_context!())
        .expect("error while running rally desktop");
}
