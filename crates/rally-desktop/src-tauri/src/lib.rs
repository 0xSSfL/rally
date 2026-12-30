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
#[cfg(target_os = "linux")]
mod fontconfig;
mod logging;
mod updates;
mod voice;

/// Hide COLRv1 emoji fonts from the bundled WebKitGTK/Skia, which aborts
/// rendering them (see `fontconfig`). Linux-only; a no-op elsewhere and
/// when the user already set `FONTCONFIG_FILE`/`FONTCONFIG_PATH`, and
/// outside the AppImage (native builds use system WebKitGTK). Call
/// from `main` before [`run`], i.e. before GTK/WebKit initialization.
/// Failure only logs: the app still starts, just without the guard.
pub fn install_fontconfig_colrv1_guard() {
    #[cfg(target_os = "linux")]
    {
        let cache = rally_util::Global::resolve().cache;
        if let Err(error) = fontconfig::install(&cache) {
            eprintln!("rally desktop: COLRv1 fontconfig guard not installed: {error}");
        }
    }
}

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

/// Percent-encode a password for URL userinfo (RFC 3986 unreserved set).
fn encode_userinfo(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Registration {
    url: String,
    authority: String,
    host: String,
    port: u16,
    pid: u64,
    password: Option<String>,
    version: Option<String>,
}

/// Parse a background-service registration written by the same managed
/// service the TUI uses. Only loopback HTTP registrations are trusted:
/// the managed service is local, and sending its password to a
/// registration-supplied remote host would leak it.
fn parse_registration(text: &str) -> Option<Registration> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    let pid = json.get("pid").and_then(|v| v.as_u64()).filter(|pid| *pid > 0)?;
    let raw = json.get("url")?.as_str()?.trim().trim_end_matches('/');
    let authority = raw.strip_prefix("http://")?;
    if authority.is_empty() || authority.contains(['/', '?', '#', '@']) {
        return None;
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        (host.to_string(), tail.strip_prefix(':')?.parse::<u16>().ok()?)
    } else {
        let (host, port) = authority.rsplit_once(':')?;
        (host.to_string(), port.parse::<u16>().ok()?)
    };
    if port == 0 || !matches!(host.as_str(), "127.0.0.1" | "::1" | "localhost" | "0.0.0.0") {
        return None;
    }
    let password = json
        .get("password")
        .and_then(|v| v.as_str())
        .filter(|p| !p.is_empty())
        .map(str::to_string);
    let version = json
        .get("version")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    // A wildcard bind (0.0.0.0) is reached via loopback, never as-is.
    let authority = if host == "0.0.0.0" {
        format!("127.0.0.1:{port}")
    } else {
        authority.to_string()
    };
    let host = if host == "0.0.0.0" { "127.0.0.1".to_string() } else { host };
    let url = match &password {
        Some(password) => format!("http://opencode:{}@{authority}", encode_userinfo(password)),
        None => format!("http://{authority}"),
    };
    Some(Registration { url, authority, host, port, pid, password, version })
}

#[cfg(test)]
fn registration_url(text: &str) -> Option<String> {
    parse_registration(text).map(|registration| registration.url)
}

/// Host:port of a plain `http://host:port` URL (tests/redaction helpers).
#[cfg(test)]
fn url_host_port(url: &str) -> Option<(String, u16)> {
    let rest = url.split_once("://")?.1;
    let authority = rest.rsplit('@').next()?;
    let (host, port) = authority.rsplit_once(':')?;
    let host = host.trim_matches(['[', ']']);
    if host.is_empty() {
        return None;
    }
    Some((host.to_string(), port.parse().ok()?))
}

fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let word = chunk.iter().fold(0u32, |word, byte| (word << 8) | u32::from(*byte))
            << (8 * (3 - chunk.len()));
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(ALPHABET[(word >> (18 - 6 * index)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// On Linux, bind the registration to a live rally process before the
/// password is sent anywhere: a stale file whose port was reused by an
/// impostor must not harvest it. Other platforms rely on the
/// authenticated `/api/info` pid/version probe below.
fn registration_pid_is_rally(pid: u64) -> bool {
    #[cfg(target_os = "linux")]
    {
        let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let argv0 = std::fs::read(format!("/proc/{pid}/cmdline"))
            .map(|bytes| {
                String::from_utf8_lossy(&bytes)
                    .split('\0')
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
            .unwrap_or_default();
        [exe, argv0].iter().any(|candidate| {
            let base = candidate.rsplit('/').next().unwrap_or(candidate);
            base == "rally" || base.starts_with("rally-")
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        true
    }
}

/// Authenticated identity probe, mirroring the TUI's `probe`: GET
/// `/api/info` with the registration password and require the reported
/// pid (and version, when registered) to match. A bare TCP listener is
/// never trusted.
fn probe_registration(registration: &Registration) -> bool {
    use std::io::{Read, Write};
    if !registration_pid_is_rally(registration.pid) {
        return false;
    }
    let Ok(mut addresses) = (registration.host.as_str(), registration.port).to_socket_addrs() else {
        return false;
    };
    let Some(address) = addresses.find(|address| address.ip().is_loopback()) else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(750)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(750)));
    let auth = registration
        .password
        .as_ref()
        .map(|password| {
            format!(
                "Authorization: Basic {}\r\n",
                base64_encode(format!("opencode:{password}").as_bytes())
            )
        })
        .unwrap_or_default();
    let request = format!(
        "GET /api/info HTTP/1.1\r\nHost: {}\r\n{auth}Connection: close\r\n\r\n",
        registration.authority
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut response = Vec::new();
    if stream.take(64 * 1024).read_to_end(&mut response).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&response);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    // 2xx ready, 503 waiting / 500 failed while booting: identity
    // (pid+version below) is what is trusted, matching the TUI probe.
    let status_ok = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .is_some_and(|code| (200..300).contains(&code) || code == 500 || code == 503);
    if !status_ok {
        return false;
    }
    // Chunked bodies: find the JSON object rather than decoding chunks.
    let Some(start) = body.find('{') else { return false };
    let Some(end) = body.rfind('}') else { return false };
    let Ok(info) = serde_json::from_str::<serde_json::Value>(&body[start..=end]) else {
        return false;
    };
    if info.get("pid").and_then(|v| v.as_u64()) != Some(registration.pid) {
        return false;
    }
    match &registration.version {
        Some(version) => info.get("version").and_then(|v| v.as_str()) == Some(version.as_str()),
        None => info.get("version").and_then(|v| v.as_str()).is_some(),
    }
}

/// The one registration file for this build's channel, in the same state
/// directory the CLI resolves (`$XDG_STATE_HOME` replaces, never adds to,
/// `~/.local/state`). Non-release channels register under their own name.
fn registration_path() -> std::path::PathBuf {
    let channel = rally_util::version::CHANNEL;
    let name = if rally_util::version::is_release_channel(channel) {
        "service.json".to_string()
    } else {
        format!("service-{}.json", rally_util::version::sanitize(channel))
    };
    rally_util::Global::resolve().state.join(name)
}

/// The live registered background service, if one is running and proves
/// its identity. Anything else falls through to the probe fallback.
fn registered_server_url() -> Option<String> {
    let text = std::fs::read_to_string(registration_path()).ok()?;
    let registration = parse_registration(&text)?;
    probe_registration(&registration).then_some(registration.url)
}

/// Redact userinfo before logging a server URL.
fn redact_url(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => match rest.rsplit_once('@') {
            Some((_, authority)) => format!("{scheme}://<redacted>@{authority}"),
            None => url.to_string(),
        },
        None => url.to_string(),
    }
}

/// Explicit `RALLY_SERVER_URL` wins; otherwise attach to the registered
/// background service the TUI uses (same server, auth and projects);
/// otherwise probe the ports rally usually binds (`rally serve` defaults
/// to 4096, older builds to 3000). If nothing is running we still return
/// the default URL so the UI can show a clear error.
fn resolve_server_url() -> String {
    if let Ok(url) = std::env::var("RALLY_SERVER_URL") {
        if !url.trim().is_empty() {
            return url.trim().trim_end_matches('/').to_string();
        }
    }

    if let Some(url) = registered_server_url() {
        return url;
    }

    for port in [4096, 3000] {
        if port_open(port) {
            return format!("http://127.0.0.1:{}", port);
        }
    }

    "http://127.0.0.1:4096".to_string()
}

#[cfg(test)]
mod discovery_tests {
    use super::*;

    #[test]
    fn registration_carries_port_and_auth() {
        let text = r#"{"id":"x","version":"0.3.0","url":"http://127.0.0.1:18107","pid":42,"password":"s3cret"}"#;
        assert_eq!(
            registration_url(text).as_deref(),
            Some("http://opencode:s3cret@127.0.0.1:18107")
        );
    }

    #[test]
    fn registration_without_password_is_plain() {
        let text = r#"{"url":"http://127.0.0.1:18107/","pid":42}"#;
        assert_eq!(registration_url(text).as_deref(), Some("http://127.0.0.1:18107"));
    }

    #[test]
    fn registration_rejects_malformed() {
        for text in [
            r#"{"url":"http://127.0.0.1:18107","pid":0,"password":"x"}"#,
            r#"{"url":"ftp://127.0.0.1:18107","pid":42}"#,
            r#"{"url":"https://127.0.0.1:18107","pid":42}"#,
            r#"{"url":"http://example.com:18107","pid":42,"password":"x"}"#,
            r#"{"url":"http://192.168.1.2:18107","pid":42,"password":"x"}"#,
            r#"{"url":"http://user@127.0.0.1:18107","pid":42}"#,
            r#"{"url":"http://127.0.0.1:18107/path","pid":42}"#,
            r#"{"pid":42}"#,
            "not json",
        ] {
            assert_eq!(registration_url(text), None, "{text}");
        }
    }

    #[test]
    fn password_is_percent_encoded() {
        let text = r#"{"url":"http://127.0.0.1:18107","pid":42,"password":"a/b@c:d"}"#;
        assert_eq!(
            registration_url(text).as_deref(),
            Some("http://opencode:a%2Fb%40c%3Ad@127.0.0.1:18107")
        );
    }

    #[test]
    fn host_port_and_redaction() {
        assert_eq!(
            url_host_port("http://opencode:pw@127.0.0.1:18107"),
            Some(("127.0.0.1".to_string(), 18107))
        );
        assert_eq!(redact_url("http://opencode:pw@127.0.0.1:18107"), "http://<redacted>@127.0.0.1:18107");
        assert_eq!(redact_url("http://127.0.0.1:4096"), "http://127.0.0.1:4096");
    }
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

/// Read an image from the system clipboard as a PNG data URL, or None.
/// WebKitGTK delivers screenshot pastes with an empty `clipboardData`
/// (no types/items/files) and does not reliably expose
/// `navigator.clipboard.read()`, so the composer falls back to this —
/// the read twin of `copy_text` above.
#[tauri::command]
fn read_clipboard_image() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let display = gtk::gdk::Display::default()?;
        let clipboard = gtk::Clipboard::default(&display)?;
        let pixbuf = clipboard.wait_for_image()?;
        let png = pixbuf.save_to_bufferv("png", &[]).ok()?;
        // Same 20 MiB attachment cap the composer and server enforce.
        if png.len() > 20 * 1024 * 1024 {
            return None;
        }
        Some(format!("data:image/png;base64,{}", base64_encode(&png)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Standard base64 (hand-rolled; this crate has no base64 dependency).
fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

/// A desktop notification for work that finished while the window was in the
/// background. Best effort: a missing notification daemon is not an error.
/// `silent` is set when the event's own Rally tone already sounded, so the
/// OS does not add a second sound for the same event (one event, one sound).
#[tauri::command]
fn notify_desktop(title: String, body: String, silent: bool) {
    #[cfg(target_os = "linux")]
    {
        let mut command = std::process::Command::new("notify-send");
        command.args(["--app-name=rally", "--icon=utilities-terminal"]);
        if silent {
            // Freedesktop hint: ask the daemon not to play its own sound.
            command.arg("--hint=boolean:suppress-sound:true");
        }
        let _ = command
            .args([&title, &body])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        // No `sound name` is ever attached, so the notice is silent either
        // way; `silent` needs no handling here.
        let _ = silent;
        let script = format!("display notification {:?} with title {:?}", body, title);
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = (title, body, silent);
}

pub fn run() {
    // Give X11 (dwm) a clean WM_CLASS: "rally" / "Rally" instead of the
    // binary-derived "rally-desktop" / "Rally-desktop", so window rules can
    // match the app like any other desktop app.
    glib::set_prgname(Some("rally"));
    glib::set_application_name("Rally");

    let url = resolve_server_url();
    eprintln!("rally desktop: using server at {}", redact_url(&url));

    tauri::Builder::default()
        // Native open-folder dialog; capability-scoped to `dialog:allow-open`
        // on the main webview (see capabilities/default.json).
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            logging::init();
            app.manage(ServerState { url });
            app.manage(browser::BrowserState::default());
            app.manage(voice::VoiceState::default());
            app.manage(updates::UpdateState::default());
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
            read_clipboard_image,
            notify_desktop,
            logging::log_event,
            browser::browser_open,
            browser::browser_bounds,
            browser::browser_action,
            browser::browser_screenshot,
            browser::browser_close,
            browser::browser_agent_open,
            browser::browser_agent_bounds,
            browser::browser_agent_close,
            browser::browser_agent_action,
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
            updates::update_check,
            updates::update_install_info,
            updates::update_install,
            updates::update_restart,
        ])
        .run(tauri::generate_context!())
        .expect("error while running rally desktop");
}
