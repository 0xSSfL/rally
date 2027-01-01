//! On-demand, unprivileged browser surface.
//!
//! The guest is a child webview of the main window: it is created the first
//! time a page is opened, positioned from CSS-pixel bounds sent by the
//! frontend, and destroyed when the browser pane closes. Guest page content
//! receives no application IPC permissions, so a page can never call back
//! into rally. The only initialization script is the user's own explicitly
//! enabled user scripts, passed by the main webview at creation time.
//!
//! The guest runs in one profile at a time:
//! - `default` — persistent, `WebviewBuilder::data_directory` points at
//!   `browser-profile/` inside rally's data directory (the original
//!   profile, so existing logins survive), incognito off.
//! - a named profile (slug id) — persistent, its own data directory at
//!   `browser-profiles/<id>/`, so its cookies/logins are separate.
//! - `incognito` — `incognito(true)` and no data directory: a
//!   non-persistent store that dies with the guest.
//!
//! Switching profile destroys and recreates the guest, because the data
//! directory and incognito mode are fixed at creation. On macOS
//! `data_directory` is ignored by wry, so persistent profiles instead get
//! a stable per-profile `data_store_identifier` (macOS 14+); on older
//! macOS they share the default store and isolation is not guaranteed —
//! the frontend copy says so. `clear-profile:<id>` clears one profile:
//! the live guest through `Webview::clear_all_browsing_data`, or, for a
//! profile that is not open, by deleting its data directory. On Linux,
//! WebKit web extensions (compiled `.so` files, not Chrome/Firefox
//! extensions) load from `browser-extensions/` via `extensions_path`;
//! `browser_extensions_enabled(true)` makes the same folder load unpacked
//! Chrome extensions on Windows. macOS loads neither.
//!
//! User scripts are origin-scoped: each carries match patterns and the
//! generated initialization script checks the page's scheme/host/port
//! before running it. A script with no patterns never runs. The guard
//! runs in the page world, so it scopes accidents; it is not a security
//! boundary against the page itself.
//!
//! The frontend contract is:
//! - `browser_open { url, bounds, taskId?, profile?, scripts? }` ->
//!   `BrowserStatus`, where each script is `{ code, matches }`
//! - `browser_bounds { bounds, visible }`
//! - `browser_action { action }` with `back`, `forward`, `reload`, `stop`,
//!   `zoom:<factor>`, `find:<text>`, `find-next`, `find-prev`, `find-clear`,
//!   `clear-data`, `clear-profile:<id>`, `devtools`,
//!   `open-downloads-folder` or `open-extensions-folder`
//! - `browser_close`
//! - `browser_agent_control { action, args }` -> the agent result JSON; the
//!   finite page interface in [`agent_control`], main webview only.
//!   [`agent_control`] itself refuses while the consent toggle is off and
//!   always in the incognito profile, so neither the GUI executor nor the
//!   loopback MCP server can drive an incognito guest
//! - `browser_agent_set_enabled { enabled, attachedSessionId }` -> syncs
//!   the GUI's explicit agent consent (default off; only a persisted
//!   pill/menu enable turns it on) and the currently attached session
//!   into [`BrowserState`]. Both start off/none (fail closed), the GUI
//!   clears both on unmount, and the loopback MCP tools additionally
//!   require an attached session. Main webview only
//! - event `browser-state` carrying [`BrowserStatus`] (camelCase fields:
//!   `url`, `title`, `loading`, `canGoBack`, `canGoForward`, `picking`,
//!   `profile`)
//! - event `browser-download` carrying [`BrowserDownloadEvent`]. Tauri's
//!   download handler reports only requested/finished, never progress.
//!
//! `bounds` is the frontend's `getBoundingClientRect()` in CSS pixels, so it is
//! scaled to window logical pixels before it reaches a native position: by the
//! optional `viewport` field when the frontend reports one, otherwise on Linux
//! by the main webview's native zoom level.

use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{Emitter, Manager, Webview};

/// Label of the window that hosts the guest and receives its events.
const MAIN: &str = "main";
/// Label of the default profile's child webview. Other profiles get
/// `browser-guest-<id>`: a profile switch closes the old guest and creates
/// the new one in the same command, and a fresh label cannot collide with
/// a close that has not finished. No guest label is in any capability, so
/// every guest stays without IPC.
const LABEL: &str = "browser-guest";
/// Label prefix of the isolated agent guest. It is a separate native
/// webview from the user guest: agent navigation/clicks/typing can never
/// hijack the page, scroll, form state or focus the user is looking at.
const AGENT_LABEL: &str = "browser-agent-guest";
/// The original persistent profile; its directory predates named profiles.
const DEFAULT_PROFILE: &str = "default";
/// The non-persistent profile.
const INCOGNITO_PROFILE: &str = "incognito";

type Result<T> = std::result::Result<T, String>;

/// Rectangle of the guest in CSS pixels, relative to the main window viewport.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct BrowserBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Size of the page viewport in CSS pixels (`window.innerWidth/Height`).
    /// When present it maps CSS pixels onto window logical pixels under zoom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<BrowserViewport>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub struct BrowserViewport {
    pub width: f64,
    pub height: f64,
}

/// Toolbar state, emitted on every navigation or loading change.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStatus {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Reserved for the element picker; always false until one is wired up.
    pub picking: bool,
    /// Profile the live guest was created with (`default`, `incognito`,
    /// or a named slug), so the frontend can show what is actually open
    /// rather than only what it last asked for.
    pub profile: String,
}

impl Default for BrowserStatus {
    fn default() -> Self {
        Self {
            url: String::new(),
            title: String::new(),
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            picking: false,
            profile: DEFAULT_PROFILE.into(),
        }
    }
}

/// State shared by every browser command.
pub struct BrowserState {
    status: Mutex<BrowserStatus>,
    /// Serializes create/position/close so a late command cannot touch a
    /// webview that another command is replacing or destroying.
    lifecycle: Mutex<()>,
    /// Identity of the current guest; bumped when it is created or destroyed.
    view_generation: AtomicU64,
    /// Identity of the current navigation; bumped on every navigation so a
    /// stale loading watcher stops.
    load_generation: AtomicU64,
    /// Last find-in-page text; non-Linux find repeats it through
    /// `window.find`, which continues from the current selection.
    find_text: Mutex<String>,
    /// Profile the live (or last) guest belongs to.
    active_profile: Mutex<String>,
    /// Label of the live guest webview, which depends on its profile.
    guest_label: Mutex<String>,
    /// The user's explicit agent consent, shared with the loopback MCP
    /// server (`browser_mcp`) so turning agent control off in the GUI also
    /// revokes the MCP tools, not only the GUI executor. Defaults to
    /// false (fail closed): consent itself defaults off in the GUI (only
    /// a persisted pill/menu enable turns it on), the MCP server starts
    /// in setup before the GUI mounts and syncs via
    /// `browser_agent_set_enabled`, and the GUI clears it on unmount so
    /// closing the pane revokes the gate instead of leaving it on.
    agent_enabled: AtomicBool,
    /// Session the GUI pane is currently attached to (guest page open in
    /// it), synced with the consent flag. The loopback MCP tools require
    /// this in addition to consent, so they work only inside the attached
    /// session's window — not whenever the pane is open, and not after it
    /// closes. Residual: an MCP caller carries no session identity, so
    /// this scopes by time window, not by caller; any local process that
    /// can reach the loopback port during that window is trusted to the
    /// same extent as the port itself.
    agent_attached_session: Mutex<Option<String>>,
    /// Bumped whenever consent or the attached session changes. Agent
    /// work captures it at entry and re-checks before touching the guest
    /// and before returning results, so a session switch (or consent
    /// off) mid-call cancels work that has not run yet and discards
    /// results that have. A page script already running cannot be
    /// interrupted; that residual is documented.
    agent_epoch: AtomicU64,
    /// Isolated agent guest state, independent of the user guest above.
    agent_status: Mutex<BrowserStatus>,
    agent_label: Mutex<String>,
    agent_profile: Mutex<Option<String>>,
    agent_generation: AtomicU64,
    /// Recently reported downloads, for deduping the shared-context
    /// handlers user+agent guests both register (see emit_download_once).
    download_seen: Mutex<Vec<(String, std::time::Instant)>>,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            status: Mutex::new(BrowserStatus::default()),
            lifecycle: Mutex::new(()),
            view_generation: AtomicU64::new(0),
            load_generation: AtomicU64::new(0),
            find_text: Mutex::new(String::new()),
            active_profile: Mutex::new(DEFAULT_PROFILE.into()),
            guest_label: Mutex::new(LABEL.into()),
            agent_enabled: AtomicBool::new(false),
            agent_attached_session: Mutex::new(None),
            agent_epoch: AtomicU64::new(0),
            agent_status: Mutex::new(BrowserStatus::default()),
            agent_label: Mutex::new(AGENT_LABEL.into()),
            agent_profile: Mutex::new(None),
            agent_generation: AtomicU64::new(0),
            download_seen: Mutex::new(Vec::new()),
        }
    }
}

impl BrowserState {
    fn profile(&self) -> String {
        self.active_profile
            .lock()
            .map(|profile| profile.clone())
            .unwrap_or_else(|_| DEFAULT_PROFILE.into())
    }

    /// Whether agent control is currently consented to (see the field).
    pub(crate) fn agent_enabled(&self) -> bool {
        self.agent_enabled.load(Ordering::Relaxed)
    }

    /// Session the pane is attached to, if any (see the field). The MCP
    /// layer requires this on top of consent.
    pub(crate) fn agent_attached_session(&self) -> Option<String> {
        self.agent_attached_session
            .lock()
            .ok()
            .and_then(|session| session.clone())
    }

    fn agent_epoch(&self) -> u64 {
        self.agent_epoch.load(Ordering::SeqCst)
    }

    /// The consent gate every agent path funnels through
    /// ([`agent_control`], hence both the GUI executor command and the
    /// loopback MCP tools, screenshot and upload included). Incognito
    /// refuses unconditionally — agent access would defeat its point,
    /// and the GUI never attaching there must not be bypassable through
    /// MCP — and a disabled toggle refuses everywhere, not only in the
    /// MCP layer. Re-checked where work crosses to the main thread and
    /// before results are handed back, so switching to incognito (or
    /// toggling off) mid-call cannot leak the new guest.
    fn ensure_agent_allowed(&self) -> Result<()> {
        // Direct lock, not `profile()`: that accessor falls back to
        // "default" on a poisoned mutex, which must fail closed here.
        match self.active_profile.lock() {
            Ok(profile) if *profile == INCOGNITO_PROFILE => {
                return Err("Agent browser never attaches in incognito".into());
            }
            Ok(_) => {}
            Err(_) => return Err("The browser is unavailable.".into()),
        }
        if !self.agent_enabled() {
            return Err(
                "Agent browser is not attached (stopped, incognito, or no session). It attaches by default in the desktop app; do not substitute the host browser."
                    .into(),
            );
        }
        Ok(())
    }

    /// [`Self::ensure_agent_allowed`] plus an epoch check: work that
    /// started under an older consent/attached-session epoch (session
    /// switch, consent off, pane close since it began) must not touch
    /// the guest or hand back results.
    fn ensure_agent_epoch(&self, epoch: u64) -> Result<()> {
        self.ensure_agent_allowed()?;
        if self.agent_epoch() != epoch {
            return Err("Agent browser attachment changed during the call.".into());
        }
        Ok(())
    }

    fn label(&self) -> String {
        self.guest_label
            .lock()
            .map(|label| label.clone())
            .unwrap_or_else(|_| LABEL.into())
    }

    fn agent_label(&self) -> String {
        self.agent_label
            .lock()
            .map(|label| label.clone())
            .unwrap_or_else(|_| AGENT_LABEL.into())
    }
}

/// One download lifecycle report for the frontend's downloads list.
#[derive(Clone, Serialize)]
pub struct BrowserDownloadEvent {
    /// `started`, `finished` or `failed`. No progress exists to report:
    /// Tauri's `DownloadEvent` has only requested and finished variants.
    pub state: String,
    pub url: String,
    pub path: String,
    /// Final file size in bytes when finished and statable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// A validated browser profile. The id is a strict slug because a named
/// profile's id becomes a directory name; nothing path-like can pass.
#[derive(Clone, Debug, PartialEq, Eq)]
enum BrowserProfile {
    Default,
    Incognito,
    Named(String),
}

impl BrowserProfile {
    fn id(&self) -> &str {
        match self {
            Self::Default => DEFAULT_PROFILE,
            Self::Incognito => INCOGNITO_PROFILE,
            Self::Named(id) => id,
        }
    }

    fn is_incognito(&self) -> bool {
        matches!(self, Self::Incognito)
    }

    /// Webview label for this profile's guest.
    fn label(&self) -> String {
        match self {
            Self::Default => LABEL.into(),
            profile => format!("{LABEL}-{}", profile.id()),
        }
    }

    /// Webview label for this profile's isolated agent guest.
    fn agent_label(&self) -> String {
        format!("{AGENT_LABEL}-{}", self.id())
    }

    /// Persistent data directory, or `None` for incognito. Default keeps
    /// the original `browser-profile/` so existing logins survive; named
    /// profiles live beside it under `browser-profiles/<id>/`.
    fn dir(&self, data: &Path) -> Option<PathBuf> {
        match self {
            Self::Default => Some(data.join("browser-profile")),
            Self::Named(id) => Some(data.join("browser-profiles").join(id)),
            Self::Incognito => None,
        }
    }

    /// Stable macOS website-data-store identifier for a persistent
    /// profile. `data_directory` is ignored by wry on macOS, so without
    /// this every profile would share the default store with the main
    /// webview. Derived deterministically from the id (FNV-1a expanded),
    /// so the same profile finds its store across restarts; incognito
    /// gets none and uses the non-persistent store instead.
    fn data_store_identifier(&self) -> Option<[u8; 16]> {
        if self.is_incognito() {
            return None;
        }
        let seed = format!("rally-browser-profile:{}", self.id());
        let mut identifier = [0u8; 16];
        for (index, byte) in identifier.iter_mut().enumerate() {
            let mut hash = 0xcbf2_9ce4_8422_2325u64 ^ (index as u64).wrapping_mul(0x9e37_79b9);
            for part in seed.bytes() {
                hash ^= u64::from(part);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            *byte = (hash >> 32) as u8;
        }
        Some(identifier)
    }
}

/// Parse a frontend profile id. `None` means Default (older callers).
/// Mirrors `isBrowserProfileId` in `browserData.ts`.
fn parse_profile(profile: Option<&str>) -> Result<BrowserProfile> {
    let Some(id) = profile else {
        return Ok(BrowserProfile::Default);
    };
    match id {
        DEFAULT_PROFILE => Ok(BrowserProfile::Default),
        INCOGNITO_PROFILE => Ok(BrowserProfile::Incognito),
        _ if is_profile_slug(id) => Ok(BrowserProfile::Named(id.to_owned())),
        _ => Err("Unknown browser profile.".into()),
    }
}

fn is_profile_slug(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && id.bytes().next().is_some_and(|byte| byte != b'-')
        && id.bytes().last().is_some_and(|byte| byte != b'-')
}

/// Directory WebKit loads `.so` web extensions from (Linux); on Windows
/// Tauri expects unpacked Chrome extensions there. macOS ignores it.
fn extensions_dir(data: &Path) -> PathBuf {
    data.join("browser-extensions")
}

/// `XDG_DOWNLOAD_DIR` from `user-dirs.dirs` content, if set to a real path.
fn parse_xdg_download_dir(content: &str, home: &Path) -> Option<PathBuf> {
    for line in content.lines() {
        let Some(value) = line.trim().strip_prefix("XDG_DOWNLOAD_DIR=") else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        if let Some(rest) = value.strip_prefix("$HOME/") {
            return Some(home.join(rest));
        }
        if value.starts_with('/') {
            return Some(PathBuf::from(value));
        }
        return None;
    }
    None
}

/// Where downloads land: the XDG download directory when configured,
/// otherwise `~/Downloads`, matching what wry would choose on Linux.
fn downloads_dir() -> PathBuf {
    let global = rally_util::Global::resolve();
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| global.home.join(".config"));
    if let Ok(content) = std::fs::read_to_string(config_home.join("user-dirs.dirs")) {
        if let Some(dir) = parse_xdg_download_dir(&content, &global.home) {
            return dir;
        }
    }
    global.home.join("Downloads")
}

/// A destination inside `dir` for `file_name` that overwrites nothing.
/// Only the final component of `file_name` is used, so a server-suggested
/// name can never escape the download directory.
fn unique_destination(dir: &Path, file_name: &str) -> PathBuf {
    let name = Path::new(file_name)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty() && name != "." && name != "..")
        .unwrap_or_else(|| "download".into());
    let candidate = dir.join(&name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => {
            (stem.to_owned(), format!(".{extension}"))
        }
        _ => (name.clone(), String::new()),
    };
    for counter in 1.. {
        let candidate = dir.join(format!("{stem} ({counter}){extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!()
}

/// One enabled user script as sent by the frontend: code plus the sites
/// it may run on. A bare string is refused — unscoped scripts are exactly
/// the gap this closes, so there is no legacy unscoped form.
#[derive(Debug, Deserialize)]
pub struct BrowserUserScriptInput {
    pub code: String,
    #[serde(default)]
    pub matches: Vec<String>,
}

/// One validated match pattern. Grammar mirrors
/// `normalizeUserScriptMatch` in `browserData.ts`: `*` (every site, only
/// when the user typed it), `example.com`, `*.example.com` (host and
/// subdomains), optionally scheme- and/or port-pinned.
#[derive(Debug, PartialEq)]
struct MatchPattern {
    scheme: Option<String>,
    /// Host, `*.domain`, or `*` for every site.
    host: String,
    port: Option<u16>,
}

fn parse_match_pattern(input: &str) -> Result<MatchPattern> {
    let invalid = || "A user script site pattern is invalid.".to_string();
    let value = input.trim().to_ascii_lowercase();
    if value.is_empty() || value.len() > 255 || value.chars().any(char::is_whitespace) {
        return Err(invalid());
    }
    if value == "*" {
        return Ok(MatchPattern {
            scheme: None,
            host: "*".into(),
            port: None,
        });
    }
    let (scheme, rest) = if let Some(rest) = value.strip_prefix("https://") {
        (Some("https".to_string()), rest)
    } else if let Some(rest) = value.strip_prefix("http://") {
        (Some("http".to_string()), rest)
    } else if let Some(rest) = value.strip_prefix("*://") {
        (None, rest)
    } else if value.contains("://") {
        return Err(invalid());
    } else {
        (None, value.as_str())
    };
    let host = match rest.split_once('/') {
        Some((host, "")) | Some((host, "*")) => host,
        Some(_) => return Err(invalid()),
        None => rest,
    };
    if host.is_empty() || host.contains('@') {
        return Err(invalid());
    }
    let (host, port) = if let Some(bracketed) = host.strip_prefix('[') {
        let (inside, tail) = bracketed.split_once(']').ok_or_else(invalid)?;
        if inside.is_empty() || !inside.chars().all(|c| c.is_ascii_hexdigit() || c == ':') {
            return Err(invalid());
        }
        let port = match tail {
            "" => None,
            _ => Some(
                tail.strip_prefix(':')
                    .and_then(|port| port.parse::<u16>().ok())
                    .filter(|port| *port > 0)
                    .ok_or_else(invalid)?,
            ),
        };
        (format!("[{inside}]"), port)
    } else {
        let (host, port) = match host.rsplit_once(':') {
            Some((host, port)) => (
                host,
                Some(
                    port.parse::<u16>()
                        .ok()
                        .filter(|port| *port > 0)
                        .ok_or_else(invalid)?,
                ),
            ),
            None => (host, None),
        };
        let bare = host.strip_prefix("*.").unwrap_or(host);
        let valid_label = |label: &str| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        };
        if bare.is_empty() || bare.contains('*') || !bare.split('.').all(valid_label) {
            return Err(invalid());
        }
        (host.to_owned(), port)
    };
    Ok(MatchPattern { scheme, host, port })
}

/// JS guard for one script's patterns, checked against the page's own
/// location before the script body runs. Patterns are JSON-encoded, never
/// spliced raw. This runs in the page world (initialization scripts have
/// no isolated world cross-platform), so it scopes accidents, not a
/// hostile page — the frontend copy says the same.
fn match_guard(patterns: &[MatchPattern]) -> String {
    let encoded: Vec<serde_json::Value> = patterns
        .iter()
        .map(|pattern| {
            serde_json::json!({
                "scheme": pattern.scheme,
                "host": pattern.host,
                "port": pattern.port,
            })
        })
        .collect();
    format!(
        "var __rallyPatterns = {}; \
         var __rallyScoped = __rallyPatterns.some(function (p) {{ \
           if (p.host === '*') return true; \
           if (p.scheme && location.protocol !== p.scheme + ':') return false; \
           if (p.port) {{ var effective = location.port || (location.protocol === 'https:' ? '443' : '80'); \
             if (Number(effective) !== p.port) return false; }} \
           var host = location.hostname.toLowerCase(); \
           var bare = p.host.replace(/^\\[|\\]$/g, ''); \
           if (bare.indexOf('*.') === 0) {{ var domain = bare.slice(2); \
             return host === domain || host.endsWith('.' + domain); }} \
           return host === bare; \
         }}); if (!__rallyScoped) return;",
        serde_json::to_string(&encoded).unwrap_or_else(|_| "[]".into())
    )
}

/// Validate the user's enabled scripts and combine them into one
/// initialization script. Each runs in its own function scope, behind its
/// origin guard, with errors contained, like a user-script manager; the
/// guest still has no IPC. A script with no patterns is dropped, never
/// widened to every site.
fn user_script_source(
    scripts: Option<Vec<BrowserUserScriptInput>>,
) -> Result<Option<String>> {
    let scripts = scripts.unwrap_or_default();
    if scripts.len() > 20 {
        return Err("At most 20 user scripts can run.".into());
    }
    let mut total = 0usize;
    let mut combined = String::new();
    for script in &scripts {
        if script.code.len() > 64 * 1024 {
            return Err("A user script is larger than 64 KiB.".into());
        }
        total += script.code.len();
        if total > 256 * 1024 {
            return Err("User scripts are larger than 256 KiB in total.".into());
        }
        if script.matches.is_empty() {
            continue;
        }
        if script.matches.len() > 20 {
            return Err("A user script has more than 20 site patterns.".into());
        }
        let patterns = script
            .matches
            .iter()
            .map(|pattern| parse_match_pattern(pattern))
            .collect::<Result<Vec<_>>>()?;
        combined.push_str("(function () { try {\n");
        combined.push_str(&match_guard(&patterns));
        combined.push('\n');
        combined.push_str(&script.code);
        combined.push_str(
            "\n} catch (error) { console.error('[rally user script]', error); } })();\n",
        );
    }
    Ok((!combined.is_empty()).then_some(combined))
}

/// Only rally's main webview may drive the guest. The guest itself, and any
/// other webview, is refused before touching state.
fn guard(caller: &Webview) -> Result<()> {
    if caller.label() == MAIN {
        Ok(())
    } else {
        Err("Browser content has no application access.".into())
    }
}

fn normalize_url(input: &str) -> Result<tauri::Url> {
    if input.chars().any(char::is_control) {
        return Err("Enter an HTTP or HTTPS URL.".into());
    }
    let input = input.trim();
    if input.is_empty() || input.len() > 4096 {
        return Err("Enter an HTTP or HTTPS URL.".into());
    }
    if !input.contains("://") && !input.starts_with('[') {
        if let Some((_, tail)) = input.split_once(':') {
            let port = tail.split('/').next().unwrap_or_default();
            if port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) {
                return Err("Only HTTP and HTTPS URLs can be opened.".into());
            }
        }
    }
    let candidate = if !input.is_empty()
        && input.len() <= 5
        && input.chars().all(|c| c.is_ascii_digit())
    {
        // A bare port is a local dev server, same as the frontend.
        format!("http://localhost:{input}")
    } else if input.contains("://") {
        input.to_owned()
    } else if input == "localhost"
        || input.starts_with("localhost:")
        || input.starts_with("localhost/")
        || input.starts_with("127.")
        || input.starts_with("[::1]")
    {
        format!("http://{input}")
    } else {
        format!("https://{input}")
    };
    let url = tauri::Url::parse(&candidate).map_err(|_| "Enter a valid URL.".to_string())?;
    if !allowed_url(&url) {
        return Err("Only HTTP and HTTPS URLs without embedded credentials can be opened.".into());
    }
    Ok(url)
}

fn allowed_url(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

fn validate(bounds: BrowserBounds) -> Result<()> {
    if ![bounds.x, bounds.y, bounds.width, bounds.height]
        .iter()
        .all(|v| v.is_finite())
        || bounds.x < 0.0
        || bounds.y < 0.0
        || bounds.width < 1.0
        || bounds.height < 1.0
    {
        return Err("Browser bounds are invalid.".into());
    }
    Ok(())
}

/// Scale CSS pixels to window logical pixels and clamp the rectangle inside
/// `size`. The origin stays the window's top-left corner: y grows downwards,
/// exactly like the CSS viewport the rectangle was measured in.
///
/// `fallback_scale` is used when the frontend did not report its viewport; on
/// Linux it is the main webview's native zoom level.
fn fit(
    bounds: BrowserBounds,
    size: tauri::LogicalSize<f64>,
    fallback_scale: f64,
) -> Result<BrowserBounds> {
    validate(bounds)?;
    let scale = bounds
        .viewport
        .filter(|viewport| viewport.width.is_finite() && viewport.width > 1.0)
        .map(|viewport| size.width / viewport.width)
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .unwrap_or(fallback_scale);
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let mut fitted = BrowserBounds {
        x: bounds.x * scale,
        y: bounds.y * scale,
        width: bounds.width * scale,
        height: bounds.height * scale,
        viewport: None,
    };
    fitted.x = fitted.x.min((size.width - 1.0).max(0.0));
    fitted.y = fitted.y.min((size.height - 1.0).max(0.0));
    fitted.width = fitted.width.min((size.width - fitted.x).max(1.0));
    fitted.height = fitted.height.min((size.height - fitted.y).max(1.0));
    Ok(fitted)
}

/// [`fit`] against the window's logical content size, for platforms whose
/// child webviews accept logical bounds directly.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn bounded(bounds: BrowserBounds, window: &tauri::Window) -> Result<BrowserBounds> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let size = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical::<f64>(scale);
    fit(bounds, size, 1.0)
}

/// Update the cached status and push it to the main webview.
fn update(app: &tauri::AppHandle, f: impl FnOnce(&mut BrowserStatus)) {
    if let Ok(mut status) = app.state::<BrowserState>().status.lock() {
        f(&mut status);
        let _ = app.emit_to(MAIN, "browser-state", status.clone());
    }
}

fn guest(app: &tauri::AppHandle) -> Result<Webview> {
    let label = app.state::<BrowserState>().label();
    app.get_webview(&label)
        .ok_or_else(|| "Open a page in the browser first.".into())
}

fn agent_guest(app: &tauri::AppHandle) -> Result<Webview> {
    let label = app.state::<BrowserState>().agent_label();
    app.get_webview(&label)
        .ok_or_else(|| "No agent browser tab is open. Call browser.tabs.open({url}) first.".into())
}

fn current_agent_view(app: &tauri::AppHandle, generation: u64) -> bool {
    app.state::<BrowserState>()
        .agent_generation
        .load(Ordering::SeqCst)
        == generation
}

/// Update the isolated agent guest status and push it to the main webview.
/// This never touches the user guest status/address bar.
fn update_agent(app: &tauri::AppHandle, f: impl FnOnce(&mut BrowserStatus)) {
    if let Ok(mut status) = app.state::<BrowserState>().agent_status.lock() {
        f(&mut status);
        let _ = app.emit_to(MAIN, "browser-agent-state", status.clone());
    }
}

#[cfg(target_os = "linux")]
fn sync_agent_status(view: &Webview, generation: u64) {
    use webkit2gtk::WebViewExt;
    let app = view.app_handle().clone();
    let _ = view.with_webview(move |platform| {
        if !current_agent_view(&app, generation) {
            return;
        }
        let native = platform.inner();
        update_agent(&app, |status| {
            if let Some(url) = native.uri() {
                status.url = url.to_string();
            }
            if let Some(title) = native.title() {
                status.title = clip(&title, 300);
            }
            status.loading = native.is_loading();
            status.can_go_back = native.can_go_back();
            status.can_go_forward = native.can_go_forward();
        });
    });
}

#[cfg(not(target_os = "linux"))]
fn sync_agent_status(view: &Webview, generation: u64) {
    if !current_agent_view(view.app_handle(), generation) {
        return;
    }
    if let Ok(url) = view.url() {
        update_agent(view.app_handle(), |status| status.url = url.to_string());
    }
}

/// Explicit media settings for the guest (YouTube/MSE): do not rely on
/// WebKitGTK defaults differing by distro/build. Playback itself is
/// GStreamer; the AppImage must bundle its plugins (bundleMediaFramework
/// + verify-appimage-media.sh), these settings only enable the APIs.
fn configure_media(view: &Webview) {
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::{SettingsExt, WebViewExt};
        let _ = view.with_webview(|platform| {
            if let Some(settings) = platform.inner().settings() {
                settings.set_enable_media(true);
                settings.set_enable_mediasource(true);
                settings.set_enable_media_capabilities(true);
                settings.set_enable_encrypted_media(true);
                settings.set_enable_fullscreen(true);
                settings.set_media_playback_allows_inline(true);
                settings.set_media_playback_requires_user_gesture(true);
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    let _ = view;
}

/// Report a download once. User and agent guests share one WebContext
/// per profile, so every guest creation registers another download
/// closure on it and one download fires them all; identical
/// state|url|path reports inside a short window are duplicates.
fn emit_download_once(app: &tauri::AppHandle, event: BrowserDownloadEvent) {
    let key = format!("{}|{}|{}", event.state, event.url, event.path);
    let now = std::time::Instant::now();
    if let Ok(mut seen) = app.state::<BrowserState>().download_seen.lock() {
        seen.retain(|(_, at)| now.duration_since(*at) < Duration::from_secs(5));
        if seen.iter().any(|(existing, _)| existing == &key) {
            return;
        }
        seen.push((key, now));
    }
    let _ = app.emit_to(MAIN, "browser-download", event);
}

fn current_view(app: &tauri::AppHandle, generation: u64) -> bool {
    app.state::<BrowserState>()
        .view_generation
        .load(Ordering::SeqCst)
        == generation
}

fn clip(value: &str, max: usize) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

/// Read the native view's URL, title and history flags into the status.
#[cfg(target_os = "linux")]
fn sync_status(view: &Webview, generation: u64) {
    use webkit2gtk::WebViewExt;
    let app = view.app_handle().clone();
    let _ = view.with_webview(move |platform| {
        if !current_view(&app, generation) {
            return;
        }
        let native = platform.inner();
        update(&app, |status| {
            if let Some(url) = native.uri() {
                status.url = url.to_string();
            }
            if let Some(title) = native.title() {
                status.title = clip(&title, 300);
            }
            status.loading = native.is_loading();
            status.can_go_back = native.can_go_back();
            status.can_go_forward = native.can_go_forward();
        });
    });
}

#[cfg(not(target_os = "linux"))]
fn sync_status(view: &Webview, generation: u64) {
    if !current_view(view.app_handle(), generation) {
        return;
    }
    if let Ok(url) = view.url() {
        update(view.app_handle(), |status| status.url = url.to_string());
    }
}

/// Tauri has no load-failure callback, so while a navigation is in flight,
/// read the native loading flag a bounded number of times. This settles the
/// toolbar after a failed request without an idle polling loop.
fn watch_loading(app: &tauri::AppHandle, generation: u64) {
    let watch = app
        .state::<BrowserState>()
        .load_generation
        .fetch_add(1, Ordering::SeqCst)
        + 1;
    let app = app.clone();
    std::thread::spawn(move || {
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(500));
            let state = app.state::<BrowserState>();
            if !current_view(&app, generation)
                || state.load_generation.load(Ordering::SeqCst) != watch
            {
                return;
            }
            if !state.status.lock().map(|s| s.loading).unwrap_or(false) {
                return;
            }
            if let Ok(view) = guest(&app) {
                sync_status(&view, generation);
            } else {
                return;
            }
        }
    });
}

/// Place the guest at `bounds`.
///
/// On Linux Tauri builds child webviews with `build_gtk(default_vbox)`, so wry
/// packs them into the window's `GtkBox` below the app webview and
/// `set_bounds` is a no-op (the parent is not a `GtkFixed`). The guest is
/// reparented into a `GtkOverlay` covering the window and its geometry is
/// driven directly, which is the only way the frontend's rectangle is honored.
#[cfg(target_os = "linux")]
fn position(view: &Webview, bounds: BrowserBounds) -> Result<()> {
    view.with_webview(move |platform| {
        linux::place(&platform.inner(), bounds);
    })
    .map_err(|e| e.to_string())
}

#[cfg(not(target_os = "linux"))]
fn position(view: &Webview, bounds: BrowserBounds) -> Result<()> {
    let bounds = bounded(bounds, &view.window())?;
    view.set_bounds(tauri::Rect {
        position: tauri::LogicalPosition::new(bounds.x, bounds.y).into(),
        size: tauri::LogicalSize::new(bounds.width, bounds.height).into(),
    })
    .map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
mod linux {
    //! GTK geometry for the guest, on the main thread.
    use gtk::prelude::*;
    use webkit2gtk::{WebView, WebViewExt};

    use super::BrowserBounds;

    /// Name of the overlay wrapping the window's content.
    const OVERLAY: &str = "rally-browser-overlay";

    fn ancestor<T: IsA<gtk::Widget>>(widget: &gtk::Widget) -> Option<T> {
        let mut node = widget.parent();
        while let Some(current) = node {
            if let Ok(found) = current.clone().downcast::<T>() {
                return Some(found);
            }
            node = current.parent();
        }
        None
    }

    /// Wrap the window's content in a `GtkOverlay` once, so the guest can
    /// float above the app instead of sharing the vertical box with it.
    fn overlay(window: &gtk::Window) -> gtk::Overlay {
        if let Some(child) = window.child() {
            if let Ok(existing) = child.clone().downcast::<gtk::Overlay>() {
                if existing.widget_name() == OVERLAY {
                    return existing;
                }
            }
            window.remove(&child);
            let overlay = gtk::Overlay::new();
            overlay.set_widget_name(OVERLAY);
            overlay.add(&child);
            window.add(&overlay);
            overlay.show();
            return overlay;
        }
        let overlay = gtk::Overlay::new();
        overlay.set_widget_name(OVERLAY);
        window.add(&overlay);
        overlay.show();
        overlay
    }

    /// The app's own webview, i.e. the first `WebView` that is not the guest.
    fn app_webview(window: &gtk::Window, guest: &gtk::Widget) -> Option<WebView> {
        fn walk(widget: &gtk::Widget, guest: &gtk::Widget) -> Option<WebView> {
            if widget != guest {
                if let Ok(view) = widget.clone().downcast::<WebView>() {
                    return Some(view);
                }
            }
            let container = widget.clone().downcast::<gtk::Container>().ok()?;
            container
                .children()
                .into_iter()
                .find_map(|child| walk(&child, guest))
        }
        walk(window.upcast_ref(), guest)
    }

    pub(super) fn place(guest: &WebView, bounds: BrowserBounds) {
        let widget = guest.upcast_ref::<gtk::Widget>();
        let Some(window) = ancestor::<gtk::Window>(widget) else {
            return;
        };
        let overlay = overlay(&window);
        let app = app_webview(&window, widget);
        // CSS pixels belong to the app webview's zoomed viewport.
        let width = app
            .as_ref()
            .map(|view| view.allocated_width() as f64)
            .unwrap_or_else(|| window.allocated_width() as f64)
            .max(1.0);
        let height = app
            .as_ref()
            .map(|view| view.allocated_height() as f64)
            .unwrap_or_else(|| window.allocated_height() as f64)
            .max(1.0);
        let zoom = app.as_ref().map(WebViewExt::zoom_level).unwrap_or(1.0);
        let Ok(bounds) = super::fit(bounds, tauri::LogicalSize::new(width, height), zoom) else {
            return;
        };
        if !matches!(widget.parent(), Some(parent) if parent.is::<gtk::Overlay>()) {
            if let Some(parent) = widget
                .parent()
                .and_then(|parent| parent.downcast::<gtk::Container>().ok())
            {
                parent.remove(widget);
            }
            overlay.add_overlay(widget);
        }
        widget.set_halign(gtk::Align::Start);
        widget.set_valign(gtk::Align::Start);
        widget.set_hexpand(false);
        widget.set_vexpand(false);
        widget.set_margin_start(bounds.x.round() as i32);
        widget.set_margin_top(bounds.y.round() as i32);
        widget.set_size_request(
            bounds.width.round().max(1.0) as i32,
            bounds.height.round().max(1.0) as i32,
        );
        widget.show();
    }
}

/// Open a URL in the guest, creating the child webview on first use and
/// recreating it when the requested profile differs from the live guest's
/// (data directory / incognito are creation-time settings).
#[tauri::command]
pub async fn browser_open(
    caller: Webview,
    app: tauri::AppHandle,
    url: String,
    bounds: BrowserBounds,
    task_id: Option<String>,
    profile: Option<String>,
    scripts: Option<Vec<BrowserUserScriptInput>>,
) -> Result<BrowserStatus> {
    guard(&caller)?;
    let url = normalize_url(&url)?;
    validate(bounds)?;
    let profile = parse_profile(profile.as_deref())?;
    // Validated on every open, applied only when the guest is created:
    // an initialization script cannot be swapped into a live webview, so
    // script changes take effect when the guest is recreated (panel
    // reopen, profile switch, or the scripts panel's reopen action).
    let user_scripts = user_script_source(scripts)?;
    let window = caller.window();
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    // Accepted for the frontend contract; the guest is shared by the window
    // and never receives the calling task's identifier.
    let _ = task_id;
    // A live guest in another profile cannot be retargeted: destroy it so
    // the creation branch below builds this profile's guest. Bumping the
    // generation first silences the old guest's callbacks.
    if state.profile() != profile.id() {
        close_agent_guest_locked(&app);
        if let Ok(view) = guest(&app) {
            state.view_generation.fetch_add(1, Ordering::SeqCst);
            view.close().map_err(|e| e.to_string())?;
        }
    }
    if let Ok(mut active) = state.active_profile.lock() {
        *active = profile.id().to_owned();
    }
    if let Ok(mut label) = state.guest_label.lock() {
        *label = profile.label();
    }
    let profile_id = profile.id().to_owned();
    update(&app, |s| {
        s.url = url.to_string();
        s.title = url.host_str().unwrap_or_default().into();
        s.loading = true;
        s.can_go_back = false;
        s.can_go_forward = false;
        s.profile = profile_id;
    });
    if let Ok(agent) = agent_guest(&app) { let _ = agent.hide(); }
    if let Ok(view) = guest(&app) {
        position(&view, bounds)?;
        view.show().map_err(|e| e.to_string())?;
        view.navigate(url).map_err(|e| e.to_string())?;
    } else {
        let generation = state.view_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let nav_app = app.clone();
        let guest_label = profile.label();
        // Persistent profiles live in rally's own data directory. Failing
        // to create one is an error, never a silent fall back to an
        // ephemeral profile that would lose logins without saying so.
        // Incognito gets no directory at all.
        let data = rally_util::Global::resolve().data;
        let profile_dir = profile.dir(&data);
        if let Some(dir) = &profile_dir {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("Could not create the browser profile: {e}"))?;
        }
        let extensions = extensions_dir(&data);
        let _ = std::fs::create_dir_all(&extensions);
        let download_app = app.clone();
        let mut builder = tauri::webview::WebviewBuilder::new(
            &guest_label,
            tauri::WebviewUrl::External(url),
        )
        // Never steal keyboard focus from the chat/composer (or another
        // app) when the guest is created: the user clicks into the page
        // explicitly if they want to type there.
        .focused(false)
        .incognito(profile.is_incognito())
        // Windows only: without this, `extensions_path` is a no-op there.
        // Linux/macOS ignore it. Note WebView2 fixes environment options
        // per data directory, so a Windows profile created by an older
        // build without this flag may need its folder cleared once.
        .browser_extensions_enabled(true)
        .extensions_path(&extensions);
        if let Some(dir) = profile_dir {
            builder = builder.data_directory(dir);
        }
        if let Some(identifier) = profile.data_store_identifier() {
            // macOS 14+: the only way to isolate a persistent profile
            // there, since wry ignores `data_directory` on macOS.
            builder = builder.data_store_identifier(identifier);
        }
        let mut builder = builder
            // Developer extras on the guest only, so the menu's DevTools
            // item can show the WebKit inspector. The main webview's own
            // devtools setting is untouched.
            .devtools(true)
            .on_navigation(move |url| {
                if !current_view(&nav_app, generation) || !allowed_url(url) {
                    return false;
                }
                update(&nav_app, |s| {
                    s.url = url.to_string();
                    s.loading = true;
                });
                watch_loading(&nav_app, generation);
                true
            })
            .on_new_window({
                // `target="_blank"` / window.open: there is no second
                // window to give the page, so follow the link in this
                // guest instead of silently dropping the click. Only
                // web URLs, same as every other navigation.
                let app = app.clone();
                let label = guest_label.clone();
                move |url, _| {
                    if allowed_url(&url) && current_view(&app, generation) {
                        if let Some(view) = app.get_webview(&label) {
                            let _ = view.navigate(url);
                        }
                    }
                    tauri::webview::NewWindowResponse::Deny
                }
            })
            .on_download(move |_, event| {
                // The handler is registered on the shared web context, so
                // after a pane reopen an older closure may also fire.
                // Only the current guest's closure reports; every closure
                // still allows the download.
                let report = current_view(&download_app, generation);
                match event {
                    tauri::webview::DownloadEvent::Requested { url, destination } => {
                        let dir = downloads_dir();
                        let _ = std::fs::create_dir_all(&dir);
                        let suggested = destination
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "download".into());
                        *destination = unique_destination(&dir, &suggested);
                        if report {
                            emit_download_once(&download_app, BrowserDownloadEvent {
                                    state: "started".into(),
                                    url: url.to_string(),
                                    path: destination.display().to_string(),
                                    size: None,
                                },
                            );
                        }
                        true
                    }
                    tauri::webview::DownloadEvent::Finished { url, path, success } => {
                        if report {
                            emit_download_once(&download_app, BrowserDownloadEvent {
                                    state: if success { "finished" } else { "failed" }.into(),
                                    url: url.to_string(),
                                    size: path
                                        .as_ref()
                                        .and_then(|path| std::fs::metadata(path).ok())
                                        .map(|meta| meta.len()),
                                    path: path
                                        .map(|path| path.display().to_string())
                                        .unwrap_or_default(),
                                },
                            );
                        }
                        true
                    }
                    _ => true,
                }
            })
            .on_document_title_changed(move |view, title| {
                if !current_view(view.app_handle(), generation) {
                    return;
                }
                update(view.app_handle(), |s| s.title = clip(&title, 300));
                sync_status(&view, generation);
            })
            .on_page_load(move |view, payload| {
                if !current_view(view.app_handle(), generation) {
                    return;
                }
                update(view.app_handle(), |s| {
                    s.url = payload.url().to_string();
                    s.loading = matches!(payload.event(), tauri::webview::PageLoadEvent::Started);
                });
                sync_status(&view, generation);
            });
        // Console capture from document start, but only with explicit
        // consent already on at guest creation (and never in incognito):
        // without consent nothing may wrap or buffer the page's console
        // for the agent. Enabling consent later installs the hook into
        // the live guest (see `browser_agent_set_enabled`) and the agent
        // script re-installs it per action, so early messages on pages
        // loaded before consent are simply not captured — honest, not
        // retroactive. Main frame only, like user scripts.
        if !profile.is_incognito() && state.agent_enabled() {
            builder = builder.initialization_script(CONSOLE_HOOK);
        }
        if let Some(source) = user_scripts {
            builder = builder.initialization_script(source);
        }
        let view = window
            .add_child(
                builder,
                tauri::LogicalPosition::new(bounds.x, bounds.y),
                tauri::LogicalSize::new(bounds.width, bounds.height),
            )
            .map_err(|e| {
                state.view_generation.fetch_add(1, Ordering::SeqCst);
                update(&app, |s| s.loading = false);
                format!("Could not open the browser: {e}")
            })?;
        configure_media(&view);
        if let Ok(agent) = agent_guest(&app) { let _ = agent.hide(); }
        view.show().map_err(|e| e.to_string())?;
        // The position passed to add_child is ignored on Linux; place once the
        // widget exists so every platform ends up at the same rectangle.
        position(&view, bounds)?;
    }
    state
        .status
        .lock()
        .map(|s| s.clone())
        .map_err(|e| e.to_string())
}

/// Move, show or hide the guest as the frontend layout changes.
#[tauri::command]
pub async fn browser_bounds(
    caller: Webview,
    app: tauri::AppHandle,
    bounds: BrowserBounds,
    visible: bool,
) -> Result<()> {
    guard(&caller)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    // A layout pass can run before the guest exists or after it closed.
    // There is nothing to place: ignore the stale rectangle.
    let Ok(view) = guest(&app) else {
        return Ok(());
    };
    if visible {
        // A hidden or collapsed pane measures 0x0; that is stale, not fatal.
        if validate(bounds).is_err() {
            return Ok(());
        }
        // Exactly one guest shown: showing the user's hides the agent's.
        if let Ok(agent) = agent_guest(&app) {
            let _ = agent.hide();
        }
        position(&view, bounds)?;
        view.show().map_err(|e| e.to_string())?;
        let generation = state.view_generation.load(Ordering::SeqCst);
        sync_status(&view, generation);
    } else {
        view.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// One validated `browser_action` request.
#[derive(Debug, PartialEq)]
enum BrowserAction {
    Back,
    Forward,
    Reload,
    Stop,
    Zoom(f64),
    Find(String),
    FindNext,
    FindPrevious,
    FindClear,
    ClearData,
    ClearProfile(BrowserProfile),
    Devtools,
    OpenDownloadsFolder,
    OpenExtensionsFolder,
}

fn parse_action(action: &str) -> Result<BrowserAction> {
    Ok(match action {
        "back" => BrowserAction::Back,
        "forward" => BrowserAction::Forward,
        "reload" => BrowserAction::Reload,
        "stop" => BrowserAction::Stop,
        "find-next" => BrowserAction::FindNext,
        "find-prev" => BrowserAction::FindPrevious,
        "find-clear" => BrowserAction::FindClear,
        "clear-data" => BrowserAction::ClearData,
        "devtools" => BrowserAction::Devtools,
        "open-downloads-folder" => BrowserAction::OpenDownloadsFolder,
        "open-extensions-folder" => BrowserAction::OpenExtensionsFolder,
        _ => {
            if let Some(factor) = action.strip_prefix("zoom:") {
                let factor: f64 = factor
                    .parse()
                    .map_err(|_| "Unknown browser action.".to_string())?;
                if !factor.is_finite() || !(0.25..=5.0).contains(&factor) {
                    return Err("Zoom must be between 25% and 500%.".into());
                }
                BrowserAction::Zoom(factor)
            } else if let Some(profile) = action.strip_prefix("clear-profile:") {
                BrowserAction::ClearProfile(parse_profile(Some(profile))?)
            } else if let Some(text) = action.strip_prefix("find:") {
                if text.chars().count() > 500 || text.chars().any(char::is_control) {
                    return Err("Find text is too long.".into());
                }
                BrowserAction::Find(text.to_owned())
            } else {
                return Err("Unknown browser action.".into());
            }
        }
    })
}

/// Open a fixed, shell-chosen folder in the system file manager. The
/// frontend picks which of the two folders, never a path.
fn open_folder(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Could not open {}: {e}", dir.display()))?;
    #[cfg(target_os = "linux")]
    let mut command = std::process::Command::new("xdg-open");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut command = std::process::Command::new("explorer");
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    return Err("Opening folders is not supported on this platform.".into());
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        command
            .arg(dir)
            .spawn()
            .map_err(|e| format!("Could not open {}: {e}", dir.display()))?;
        Ok(())
    }
}

/// Find in page. Linux uses WebKit's FindController (case-insensitive,
/// wrapping); other platforms use `window.find`, repeating the stored
/// text for next/previous. The text is JSON-encoded, never spliced raw.
fn find_in_page(app: &tauri::AppHandle, view: &Webview, action: &BrowserAction) -> Result<()> {
    let state = app.state::<BrowserState>();
    let text = match action {
        BrowserAction::Find(text) => {
            if let Ok(mut stored) = state.find_text.lock() {
                *stored = text.clone();
            }
            text.clone()
        }
        _ => state
            .find_text
            .lock()
            .map(|stored| stored.clone())
            .unwrap_or_default(),
    };
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::{FindControllerExt, WebViewExt};
        // WEBKIT_FIND_OPTIONS_CASE_INSENSITIVE | WEBKIT_FIND_OPTIONS_WRAP_AROUND
        const OPTIONS: u32 = 1 | 16;
        let action = match action {
            BrowserAction::Find(_) => 0,
            BrowserAction::FindNext => 1,
            BrowserAction::FindPrevious => 2,
            _ => 3,
        };
        view.with_webview(move |platform| {
            let Some(controller) = platform.inner().find_controller() else {
                return;
            };
            match action {
                0 => {
                    if text.is_empty() {
                        controller.search_finish();
                    } else {
                        controller.search(&text, OPTIONS, 10_000);
                    }
                }
                1 => controller.search_next(),
                2 => controller.search_previous(),
                _ => controller.search_finish(),
            }
        })
        .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let script = match action {
            BrowserAction::FindClear => {
                "window.getSelection()?.removeAllRanges()".to_owned()
            }
            BrowserAction::FindPrevious => format!(
                "window.find({}, false, true, true)",
                serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".into())
            ),
            _ => format!(
                "window.find({}, false, false, true)",
                serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".into())
            ),
        };
        view.eval(script).map_err(|e| e.to_string())
    }
}

/// Clear one profile's cookies, cache and site data.
///
/// The open profile clears through the live guest
/// (`clear_all_browsing_data`, asynchronous; the loaded page keeps its
/// in-memory state until it reloads). A persistent profile that is not
/// open clears by deleting its data directory — the path is built here
/// from the validated slug, never taken from the frontend. Incognito
/// that is not open has nothing stored, so clearing it is a no-op. On
/// macOS a closed profile's website data store cannot be reached without
/// opening it, so that case is an honest error instead of a fake success.
fn clear_profile(app: &tauri::AppHandle, profile: &BrowserProfile) -> Result<()> {
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    if state.profile() == profile.id() {
        if let Ok(view) = guest(app) {
            return view.clear_all_browsing_data().map_err(|e| e.to_string());
        }
    }
    if profile.is_incognito() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let _ = profile;
        Err("Open that profile first, then clear it: on macOS its stored site data can only be cleared while it is open.".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let data = rally_util::Global::resolve().data;
        let Some(dir) = profile.dir(&data) else {
            return Ok(());
        };
        match rally_util::fs::remove_dir_all_guarded(&dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!(
                "Could not clear the {} profile: {error}",
                profile.id()
            )),
        }
    }
}

/// Toolbar operations: history, reload/stop, zoom, find, clear site data,
/// devtools and the two fixed folder openers.
#[tauri::command]
pub async fn browser_action(caller: Webview, app: tauri::AppHandle, action: String) -> Result<()> {
    guard(&caller)?;
    let action = parse_action(&action)?;
    match action {
        BrowserAction::OpenDownloadsFolder => return open_folder(&downloads_dir()),
        BrowserAction::OpenExtensionsFolder => {
            let data = rally_util::Global::resolve().data;
            return open_folder(&extensions_dir(&data));
        }
        _ => {}
    }
    if let BrowserAction::ClearProfile(profile) = &action {
        return clear_profile(&app, profile);
    }
    let generation = app
        .state::<BrowserState>()
        .view_generation
        .load(Ordering::SeqCst);
    let view = guest(&app)?;
    match &action {
        BrowserAction::Zoom(factor) => {
            view.set_zoom(*factor).map_err(|e| e.to_string())?;
        }
        BrowserAction::Find(_)
        | BrowserAction::FindNext
        | BrowserAction::FindPrevious
        | BrowserAction::FindClear => {
            find_in_page(&app, &view, &action)?;
        }
        BrowserAction::ClearData => {
            // Cookies, local/session storage, IndexedDB, HTTP cache and
            // service workers for the guest's profile context. Deletion
            // is asynchronous in the webview; the loaded page keeps its
            // in-memory state until it navigates or reloads.
            view.clear_all_browsing_data()
                .map_err(|e| e.to_string())?;
        }
        BrowserAction::Devtools => {
            #[cfg(target_os = "linux")]
            {
                use webkit2gtk::{WebInspectorExt, WebViewExt};
                view.with_webview(|platform| {
                    if let Some(inspector) = platform.inner().inspector() {
                        inspector.show();
                    }
                })
                .map_err(|e| e.to_string())?;
            }
            #[cfg(all(not(target_os = "linux"), debug_assertions))]
            view.open_devtools();
            #[cfg(all(not(target_os = "linux"), not(debug_assertions)))]
            return Err(
                "DevTools is not available in this build on this platform.".into(),
            );
        }
        BrowserAction::Back
        | BrowserAction::Forward
        | BrowserAction::Reload
        | BrowserAction::Stop => {
            #[cfg(target_os = "linux")]
            {
                use webkit2gtk::WebViewExt;
                let action = match &action {
                    BrowserAction::Back => 0,
                    BrowserAction::Forward => 1,
                    BrowserAction::Reload => 2,
                    _ => 3,
                };
                view.with_webview(move |platform| {
                    let native = platform.inner();
                    match action {
                        0 => native.go_back(),
                        1 => native.go_forward(),
                        2 => native.reload(),
                        _ => native.stop_loading(),
                    }
                })
                .map_err(|e| e.to_string())?;
            }
            #[cfg(not(target_os = "linux"))]
            view.eval(match &action {
                BrowserAction::Back => "history.back()",
                BrowserAction::Forward => "history.forward()",
                BrowserAction::Reload => "location.reload()",
                _ => "window.stop()",
            })
            .map_err(|e| e.to_string())?;
            sync_status(&view, generation);
        }
        BrowserAction::OpenDownloadsFolder
        | BrowserAction::OpenExtensionsFolder
        | BrowserAction::ClearProfile(_) => {
            unreachable!("folder and clear-profile actions return above")
        }
    }
    Ok(())
}

/// Destroy the guest and reset the toolbar state.
#[tauri::command]
pub async fn browser_close(caller: Webview, app: tauri::AppHandle) -> Result<()> {
    guard(&caller)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    state.view_generation.fetch_add(1, Ordering::SeqCst);
    if let Ok(view) = guest(&app) {
        view.close().map_err(|e| e.to_string())?;
    }
    // Keep the selected profile in the reset status; only the page goes.
    let profile = state.profile();
    update(&app, |s| {
        *s = BrowserStatus::default();
        s.profile = profile;
    });
    Ok(())
}

/// Bounded loading watcher for the agent guest (see `watch_loading`).
fn watch_agent_loading(app: &tauri::AppHandle, generation: u64) {
    let app = app.clone();
    std::thread::spawn(move || {
        for _ in 0..60 {
            std::thread::sleep(Duration::from_millis(500));
            if !current_agent_view(&app, generation) {
                return;
            }
            if !app
                .state::<BrowserState>()
                .agent_status
                .lock()
                .map(|s| s.loading)
                .unwrap_or(false)
            {
                return;
            }
            if let Ok(view) = agent_guest(&app) {
                sync_agent_status(&view, generation);
            } else {
                return;
            }
        }
    });
}

/// Destroy the isolated agent guest. Caller must hold `lifecycle`.
fn close_agent_guest_locked(app: &tauri::AppHandle) {
    let state = app.state::<BrowserState>();
    state.agent_generation.fetch_add(1, Ordering::SeqCst);
    if let Ok(view) = agent_guest(app) {
        let _ = view.close();
    }
    if let Ok(mut profile) = state.agent_profile.lock() {
        *profile = None;
    }
    update_agent(app, |status| *status = BrowserStatus::default());
}

/// Create or navigate the isolated agent guest, hidden and unfocused.
/// It shares the selected persistent profile's data directory (so an
/// explicitly consented logged-in dashboard task works) but is a
/// separate native webview/tab from the user's guest: the user's page,
/// scroll, form state and keyboard focus are never touched, and nothing
/// is shown until the user explicitly reveals the agent tab.
fn ensure_agent_guest(
    app: &tauri::AppHandle,
    url: tauri::Url,
    bounds: Option<BrowserBounds>,
    profile: Option<String>,
) -> Result<BrowserStatus> {
    let state = app.state::<BrowserState>();
    state.ensure_agent_allowed()?;
    let profile = match profile.as_deref() {
        Some(id) => parse_profile(Some(id))?,
        None => parse_profile(Some(&state.profile()))?,
    };
    if profile.is_incognito() {
        return Err("Agent browser never attaches in incognito".into());
    }
    let bounds = bounds.unwrap_or(BrowserBounds {
        x: 0.0,
        y: 0.0,
        width: 1280.0,
        height: 800.0,
        viewport: None,
    });
    validate(bounds)?;
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    state.ensure_agent_allowed()?;
    let current_profile = state
        .agent_profile
        .lock()
        .map(|profile| profile.clone())
        .unwrap_or(None);
    if current_profile.as_deref() != Some(profile.id()) {
        close_agent_guest_locked(app);
    }
    if let Ok(mut label) = state.agent_label.lock() {
        *label = profile.agent_label();
    }
    if let Ok(mut stored) = state.agent_profile.lock() {
        *stored = Some(profile.id().to_owned());
    }
    let profile_id = profile.id().to_owned();
    update_agent(app, |status| {
        status.url = url.to_string();
        status.title = url.host_str().unwrap_or_default().into();
        status.loading = true;
        status.profile = profile_id;
    });
    if let Ok(view) = agent_guest(app) {
        // Background navigation must not reveal or focus anything.
        if let Err(error) = view.hide().and_then(|()| view.navigate(url)) {
            close_agent_guest_locked(app);
            return Err(error.to_string());
        }
    } else {
        let window = match app.get_window(MAIN) {
            Some(window) => window,
            None => { close_agent_guest_locked(app); return Err("The browser is unavailable.".to_string()); }
        };
        let generation = state.agent_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let data = rally_util::Global::resolve().data;
        let profile_dir = profile.dir(&data);
        if let Some(dir) = &profile_dir {
            if let Err(error) = std::fs::create_dir_all(dir) { close_agent_guest_locked(app); return Err(format!("Could not create the browser profile: {error}")); }
        }
        let extensions = extensions_dir(&data);
        let _ = std::fs::create_dir_all(&extensions);
        let nav_app = app.clone();
        let new_window_app = app.clone();
        let new_window_label = profile.agent_label();
        let title_app = app.clone();
        let load_app = app.clone();
        let download_app = app.clone();
        let mut builder = tauri::webview::WebviewBuilder::new(
            profile.agent_label(),
            tauri::WebviewUrl::External(url),
        )
        .focused(false)
        .incognito(false)
        .browser_extensions_enabled(true)
        .extensions_path(&extensions)
        .devtools(true)
        .initialization_script(CONSOLE_HOOK)
        .on_navigation(move |url| {
            if !current_agent_view(&nav_app, generation) || !allowed_url(url) {
                return false;
            }
            update_agent(&nav_app, |status| {
                status.url = url.to_string();
                status.loading = true;
            });
            watch_agent_loading(&nav_app, generation);
            true
        })
        .on_new_window(move |url, _| {
            if allowed_url(&url) && current_agent_view(&new_window_app, generation) {
                if let Some(view) = new_window_app.get_webview(&new_window_label) {
                    let _ = view.navigate(url);
                }
            }
            tauri::webview::NewWindowResponse::Deny
        })
        .on_download(move |_, event| {
            let report = current_agent_view(&download_app, generation);
            match event {
                tauri::webview::DownloadEvent::Requested { url, destination } => {
                    let dir = downloads_dir();
                    let _ = std::fs::create_dir_all(&dir);
                    let suggested = destination
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "download".into());
                    *destination = unique_destination(&dir, &suggested);
                    if report {
                        emit_download_once(&download_app, BrowserDownloadEvent {
                                state: "started".into(),
                                url: url.to_string(),
                                path: destination.display().to_string(),
                                size: None,
                            },
                        );
                    }
                    true
                }
                tauri::webview::DownloadEvent::Finished { url, path, success } => {
                    if report {
                        emit_download_once(&download_app, BrowserDownloadEvent {
                                state: if success { "finished" } else { "failed" }.into(),
                                url: url.to_string(),
                                size: path
                                    .as_ref()
                                    .and_then(|path| std::fs::metadata(path).ok())
                                    .map(|meta| meta.len()),
                                path: path
                                    .map(|path| path.display().to_string())
                                    .unwrap_or_default(),
                            },
                        );
                    }
                    true
                }
                _ => true,
            }
        })
        .on_document_title_changed(move |view, title| {
            if !current_agent_view(&title_app, generation) {
                return;
            }
            update_agent(&title_app, |status| status.title = clip(&title, 300));
            sync_agent_status(&view, generation);
        })
        .on_page_load(move |view, payload| {
            if !current_agent_view(&load_app, generation) {
                return;
            }
            update_agent(&load_app, |status| {
                status.url = payload.url().to_string();
                status.loading = matches!(payload.event(), tauri::webview::PageLoadEvent::Started);
            });
            sync_agent_status(&view, generation);
        });
        if let Some(dir) = profile_dir {
            builder = builder.data_directory(dir);
        }
        if let Some(identifier) = profile.data_store_identifier() {
            builder = builder.data_store_identifier(identifier);
        }
        let view = window
            .add_child(
                builder,
                tauri::LogicalPosition::new(bounds.x, bounds.y),
                tauri::LogicalSize::new(bounds.width, bounds.height),
            )
            .map_err(|e| {
                close_agent_guest_locked(app);
                format!("Could not open the agent browser: {e}")
            })?;
        configure_media(&view);
        // Position/size first (add_child geometry is ignored on Linux),
        // then hide: hidden until the user explicitly reveals the tab,
        // but with a real viewport for JS/screenshots. Any failure
        // destroys the guest instead of leaving a visible overlay.
        if let Err(error) = position(&view, bounds).and_then(|()| view.hide().map_err(|e| e.to_string())) {
            close_agent_guest_locked(app);
            return Err(error.to_string());
        }
    }
    state
        .agent_status
        .lock()
        .map(|status| status.clone())
        .map_err(|e| e.to_string())
}

/// Open/navigate the isolated agent tab (hidden, unfocused).
#[tauri::command]
pub async fn browser_agent_open(
    caller: Webview,
    app: tauri::AppHandle,
    url: String,
    bounds: Option<BrowserBounds>,
    profile: Option<String>,
) -> Result<BrowserStatus> {
    guard(&caller)?;
    ensure_agent_guest(&app, normalize_url(&url)?, bounds, profile)
}

/// Show/hide the agent tab at the pane rectangle. Only the frontend's
/// explicit "Show agent tab" action passes `visible: true`.
#[tauri::command]
pub async fn browser_agent_bounds(
    caller: Webview,
    app: tauri::AppHandle,
    bounds: BrowserBounds,
    visible: bool,
) -> Result<()> {
    guard(&caller)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    let Ok(view) = agent_guest(&app) else {
        return Ok(());
    };
    if visible {
        if validate(bounds).is_err() {
            return Ok(());
        }
        // Exactly one guest shown: revealing the agent's hides the user's.
        if let Ok(user) = guest(&app) {
            let _ = user.hide();
        }
        position(&view, bounds)?;
        view.show().map_err(|e| e.to_string())?;
        let generation = state.agent_generation.load(Ordering::SeqCst);
        sync_agent_status(&view, generation);
    } else {
        view.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Close the isolated agent tab; the user guest is untouched.
#[tauri::command]
pub async fn browser_agent_close(caller: Webview, app: tauri::AppHandle) -> Result<()> {
    guard(&caller)?;
    let state = app.state::<BrowserState>();
    let _lifecycle = state
        .lifecycle
        .lock()
        .map_err(|_| "The browser is unavailable.".to_string())?;
    close_agent_guest_locked(&app);
    Ok(())
}

/// Back/forward/reload/stop in the isolated agent tab only.
#[tauri::command]
pub async fn browser_agent_action(
    caller: Webview,
    app: tauri::AppHandle,
    action: String,
) -> Result<()> {
    guard(&caller)?;
    app.state::<BrowserState>().ensure_agent_allowed()?;
    if !matches!(action.as_str(), "back" | "forward" | "reload" | "stop") {
        return Err("Unknown browser action.".into());
    }
    let view = agent_guest(&app)?;
    #[cfg(target_os = "linux")]
    {
        use webkit2gtk::WebViewExt;
        let code = match action.as_str() {
            "back" => 0,
            "forward" => 1,
            "reload" => 2,
            _ => 3,
        };
        view.with_webview(move |platform| {
            let native = platform.inner();
            match code {
                0 => native.go_back(),
                1 => native.go_forward(),
                2 => native.reload(),
                _ => native.stop_loading(),
            }
        })
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "linux"))]
    view.eval(match action.as_str() {
        "back" => "history.back()",
        "forward" => "history.forward()",
        "reload" => "location.reload()",
        _ => "window.stop()",
    })
    .map_err(|e| e.to_string())?;
    let generation = app
        .state::<BrowserState>()
        .agent_generation
        .load(Ordering::SeqCst);
    sync_agent_status(&view, generation);
    Ok(())
}

// ---------------------------------------------------------------------------
// Agent control
// ---------------------------------------------------------------------------

/// The finite page interface handed to the agent tools.
const AGENT_SCRIPT: &str = include_str!("browser_agent.js");

/// Console capture installed in the guest at document start only when
/// explicit consent is already on (never in incognito), or into the live
/// guest when consent is enabled. It buffers into
/// `window.__rallyAgent.console` (200 entries, 500 chars each, overwrites
/// counted) and always calls the original console method;
/// `browser_agent.js` installs the same hook if it is missing. Both
/// redact at capture time with the widened scrub (sensitive field values,
/// session/sid/signature/credential query values, Bearer/Basic, JWTs,
/// token prefixes, key=value pairs, path tokens; read path scrubs again).
/// Best-effort, not a guarantee: a value logged before it was typed,
/// split up, or encoded will not match. Disabling consent clears the
/// buffer and sets `consoleEnabled=false` (see `CONSOLE_CLEAR`), and
/// `push` honours that flag, so nothing buffers while consent is off.
/// Keep caps/entry shape in sync with `browser_agent.js`.
const CONSOLE_HOOK: &str = r#"(() => {
  try {
    const state = window.__rallyAgent || (window.__rallyAgent = { next: 1, prev: null, prevUrl: '' });
    state.consoleEnabled = true;
    if (state.consoleInstalled) return;
    state.consoleInstalled = true;
    state.console = state.console || [];
    state.consoleSeq = state.consoleSeq || 0;
    state.consoleDropped = state.consoleDropped || 0;
    const format = value => {
      if (value instanceof Error) return value.message || String(value);
      if (typeof value === 'string') return value;
      try { return JSON.stringify(value) ?? String(value); } catch { return String(value); }
    };
    const SENSITIVE_KEY = /pass(?:word|wd)?|pwd|token|secret|credential|session|signature|cookie|csrf|xsrf|authorization|authentication|api[-_]?key|private[-_]?key|(?:^|[-_])(?:auth|sid|sig|otp|jwt|key|code)(?:[-_]|$)/i;
    const scrub = text => {
      let out = String(text);
      for (const el of document.querySelectorAll('input,textarea,[contenteditable=true]')) {
        const hint = [el.type, el.name, el.id, el.getAttribute('autocomplete'),
          el.getAttribute('aria-label')].filter(Boolean).join(' ');
        if (el.type !== 'password' && !SENSITIVE_KEY.test(hint)) continue;
        const value = el.isContentEditable ? el.textContent : el.value;
        if (value && value.length >= 2) out = out.split(value).join('[redacted]');
      }
      out = out.replace(/\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{8,}/gi, '$1 [redacted]');
      out = out.replace(/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b/g, '[redacted]');
      out = out.replace(/\b(?:sk-(?:ant-|proj-)?[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|AIza[A-Za-z0-9_-]{20,})\b/g, '[redacted]');
      out = out.replace(/(\/\/)[^\/@\s:]+:[^\/@\s]+@/g, '$1[redacted]@');
      out = out.replace(/([?&#;])([^=&#;\s]+)=([^&#;\s]*)/g, (match, sep, key) => {
        let name = key;
        try { name = decodeURIComponent(key); } catch { /* keep raw key */ }
        return SENSITIVE_KEY.test(name) ? sep + key + '=[redacted]' : match;
      });
      out = out.replace(/(["']?\b(?:password|passwd|pwd|token|secret|credential|session|sid|signature|authorization|auth|cookie|csrf|xsrf|otp|jwt|api[-_]?key)\b["']?\s*[:=]\s*)(?!(?:Bearer|Basic)\b|\[redacted\])(?:"[^"]*"|'[^']*'|[^\s,;\]}]+)/gi, '$1[redacted]');
      return out.replace(/(^|\/)([A-Za-z0-9_-]{24,})(?=\/|$|[?#\s"'])/g, (match, sep, segment) => {
        if (/^[a-f0-9]{32,}$/i.test(segment)) return sep + '[redacted]';
        const digits = (segment.match(/[0-9]/g) || []).length;
        const upper = /[A-Z]/.test(segment), lower = /[a-z]/.test(segment);
        const token = digits > 0 && (upper || lower)
          && ((upper && lower) || digits / segment.length >= 0.2 || segment.length >= 40);
        return token ? sep + '[redacted]' : match;
      });
    };
    const push = (level, args, source) => {
      try {
        if (state.consoleEnabled === false) return;
        const full = scrub(args.map(format).join(' '));
        state.console.push({
          id: 'console_' + (++state.consoleSeq), level,
          text: full.slice(0, 500), ts: Date.now(),
          textTruncated: full.length > 500,
          ...(source && source.url ? { source } : {}),
        });
        while (state.console.length > 200) {
          state.console.shift();
          state.consoleDropped++;
        }
      } catch { /* capture must never break the page */ }
    };
    for (const level of ['debug', 'log', 'info', 'warn', 'error']) {
      const original = console[level];
      if (typeof original !== 'function') continue;
      console[level] = function (...args) { push(level, args); return original.apply(this, args); };
    }
    window.addEventListener('error', event => push('error', [event.message || 'error'],
      event.filename ? {
        url: scrub(event.filename).slice(0, 500),
        line: event.lineno || 0, column: event.colno || 0,
      } : undefined));
    window.addEventListener('unhandledrejection', event => push('error', [event.reason]));
  } catch { /* a frozen console is not fatal */ }
})();"#;

/// Run in the live guest when consent is disabled (or the pane unmounts):
/// drop every buffered console entry and stop buffering until consent is
/// enabled again. The wrappers stay installed (they cannot be cleanly
/// unwrapped) but `push` checks the flag, so they become pass-through.
const CONSOLE_CLEAR: &str = r#"(() => {
  try {
    const state = window.__rallyAgent;
    if (state) {
      state.console = [];
      state.consoleDropped = 0;
      state.consoleEnabled = false;
      state.prev = null;
    }
  } catch { /* nothing to clear */ }
})();"#;

/// Best-effort script in the live guest, on the main thread, ignoring
/// every failure (no guest, guest closing, page refusing). Used only for
/// the console hook install/clear on consent transitions — fixed scripts,
/// never agent-supplied text.
fn eval_guest_best_effort(app: &tauri::AppHandle, script: &'static str) {
    let host = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(view) = agent_guest(&host) {
            let _ = view.eval(script);
        }
    });
}

/// Every action [`agent_control`] accepts. There is deliberately no
/// evaluate/run-code action: the agent picks from this list and supplies
/// bounded JSON arguments only.
const AGENT_ACTIONS: &[&str] = &[
    "read",
    "find",
    "open",
    "click",
    "type",
    "fill_form",
    "press",
    "wait",
    "back",
    "forward",
    "reload",
    "stop",
    "hover",
    "scroll",
    "select",
    "check",
    "drag",
    "frames",
    "console",
    "network",
    "snapshot_content",
    "find_content",
    "upload",
    "drop",
    "screenshot",
    "inspect",
    "annotate",
    "clear_annotations",
    // GUI-executor only (not MCP tools): stat/read back downloads the
    // pane recorded for the current profile, restricted to the
    // downloads directory. The agent supplies a file ID to the GUI,
    // never a path; these actions exist so files.list/files.get can
    // report real sizes and bytes instead of fabricated ones.
    "download_stat",
    "download_read",
];

/// Total decoded cap for `upload`/`drop` files (5 MiB).
const MAX_UPLOAD_BYTES: usize = 5 * 1024 * 1024;
/// Cap for a screenshot PNG (5 MiB); larger captures are refused rather
/// than handed to the agent as a huge base64 blob.
const MAX_SCREENSHOT_BYTES: usize = 5 * 1024 * 1024;
/// Base64 characters that can encode [`MAX_UPLOAD_BYTES`].
const MAX_UPLOAD_BASE64_CHARS: usize = MAX_UPLOAD_BYTES.div_ceil(3) * 4;

/// Run a script in the guest and wait for the value the page returns.
///
/// The guest lives on the GTK main thread, so the script is queued there and
/// the answer comes back through a channel with a hard deadline: a page that
/// never returns must not hang the caller.
fn evaluate(app: &tauri::AppHandle, epoch: u64, script: String) -> Result<String> {
    // `epoch` is the caller's, captured at `agent_control` entry — not
    // re-captured here, or a consent/session change between entry and
    // this call would silently adopt the new epoch and run anyway.
    app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
    if agent_guest(app).is_err() {
        return Err("No agent browser tab is open. Call browser.tabs.open({url}) first.".into());
    }
    let (sender, receiver) = std::sync::mpsc::channel::<Result<String>>();
    let sender = Mutex::new(Some(sender));
    let host = app.clone();
    app.run_on_main_thread(move || {
        // Re-check on the main thread, at the moment the guest is
        // resolved: a profile switch to incognito (or toggling agent
        // control off) since the call started must not let the script
        // run in the new guest.
        let view = match host
            .state::<BrowserState>()
            .ensure_agent_epoch(epoch)
            .and_then(|()| agent_guest(&host))
        {
            Ok(view) => view,
            Err(error) => {
                if let Ok(mut sender) = sender.lock() {
                    if let Some(sender) = sender.take() {
                        let _ = sender.send(Err(error));
                    }
                }
                return;
            }
        };
        let _ = view.eval_with_callback(script, move |value| {
            if let Ok(mut sender) = sender.lock() {
                if let Some(sender) = sender.take() {
                    let _ = sender.send(Ok(value));
                }
            }
        });
    })
    .map_err(|error| error.to_string())?;
    let value = receiver
        .recv_timeout(Duration::from_secs(10))
        .map_err(|_| "The browser did not answer in time.".to_string())??;
    // Switched to incognito, toggled off, or switched session while the
    // page answered: discard the result rather than hand it to the agent.
    app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
    Ok(value)
}

fn arg_str<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(serde_json::Value::as_str)
}

/// A bounded element target: `ref` (e1, e2, ...) or a CSS `selector`.
fn require_target(args: &serde_json::Value) -> Result<()> {
    match arg_str(args, "ref").or_else(|| arg_str(args, "selector")) {
        Some(target) if !target.is_empty() && target.chars().count() <= 2048 => Ok(()),
        _ => Err("Missing element ref. Read the page first.".into()),
    }
}

/// Clamp an optional integer argument into `min..=max`, writing the clamped
/// value back so the page script sees the same bound Rust enforced.
fn clamp_arg(args: &mut serde_json::Value, key: &str, min: i64, max: i64) -> Result<()> {
    if let Some(value) = args.get(key) {
        let number = value
            .as_f64()
            .filter(|number| number.is_finite())
            .ok_or_else(|| format!("{key} must be a number."))?;
        args[key] = serde_json::json!((number as i64).clamp(min, max));
    }
    Ok(())
}

/// Validate `upload`/`drop` files: at most 10, each
/// `{name, mime?, dataBase64}` with well-formed base64 and at most
/// [`MAX_UPLOAD_BYTES`] decoded in total. Names are reduced to a basename
/// in the page script; control characters are refused here.
fn validate_files(args: &serde_json::Value) -> Result<()> {
    let files = args
        .get("files")
        .and_then(serde_json::Value::as_array)
        .filter(|files| !files.is_empty() && files.len() <= 10)
        .ok_or("Provide between 1 and 10 files.")?;
    let mut total_chars = 0usize;
    let mut total_bytes = 0usize;
    for file in files {
        if let Some(name) = file.get("name") {
            let name = name.as_str().ok_or("File name must be text.")?;
            if name.chars().count() > 512 || name.chars().any(char::is_control) {
                return Err("File name is invalid.".into());
            }
        }
        if let Some(mime) = file.get("mime") {
            let mime = mime.as_str().ok_or("File mime must be text.")?;
            if mime.chars().count() > 128 {
                return Err("File mime is invalid.".into());
            }
        }
        let encoded = arg_str(file, "dataBase64").ok_or("Each file needs dataBase64.")?;
        let padding = encoded.bytes().rev().take_while(|byte| *byte == b'=').count();
        let body = &encoded[..encoded.len() - padding];
        if padding > 2
            || encoded.len() % 4 == 1
            || (padding > 0 && encoded.len() % 4 != 0)
            || !body
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/')
        {
            return Err("A file is not valid base64.".into());
        }
        total_chars += encoded.len();
        total_bytes += (encoded.len() * 3 / 4).saturating_sub(padding);
        if total_chars > MAX_UPLOAD_BASE64_CHARS || total_bytes > MAX_UPLOAD_BYTES {
            return Err("Files are larger than 5 MiB in total.".into());
        }
    }
    Ok(())
}

/// Validate and normalize a `press` key/chord in place (`key` +
/// `modifiers` the guest dispatches). Mirrors the GUI executor's
/// `parsePressKey` (lib/browserAgent.ts): a single character, a named
/// key, or a chord like `Control+A` / `Shift+Tab` with Alt/Control/Meta/
/// Shift modifiers (aliases allowed, duplicates refused). Anything else
/// — unknown modifier, unknown multi-character key, empty chord part —
/// is refused here, so the MCP `browser_press` path (which never passes
/// through the GUI's parser) cannot dispatch a meaningless key event
/// into the page. The GUI form (canonical key, e.g. `" "` for Space,
/// plus a separate `modifiers` array) is accepted and merged.
fn validate_press_args(args: &mut serde_json::Value) -> Result<()> {
    const NAMED_KEYS: &[&str] = &[
        "Enter", "Escape", "Tab", "Backspace", "Delete", "Insert", "Home", "End",
        "PageUp", "PageDown", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
        "Space", "CapsLock",
    ];
    let unknown = || {
        "press needs a named key, single character, or chord like Enter or Control+A."
            .to_string()
    };
    let raw = arg_str(args, "key").unwrap_or_default().to_owned();
    if raw.is_empty() || raw.chars().count() > 64 {
        return Err(unknown());
    }
    // Static names only: borrowing them out of `args` would block
    // writing the normalized key/modifiers back into it below.
    let mut modifiers: Vec<&'static str> = Vec::new();
    if let Some(list) = args.get("modifiers") {
        let list = list
            .as_array()
            .filter(|items| items.len() <= 4)
            .ok_or("modifiers must be an array of at most 4.")?;
        for modifier in list {
            let name: &'static str = match modifier.as_str() {
                Some("Alt") => "Alt",
                Some("Control") => "Control",
                Some("Meta") => "Meta",
                Some("Shift") => "Shift",
                _ => return Err("modifiers must be Alt, Control, Meta or Shift.".into()),
            };
            if modifiers.contains(&name) {
                return Err("modifiers must be Alt, Control, Meta or Shift.".into());
            }
            modifiers.push(name);
        }
    }
    // The GUI sends Space already converted to a literal space, which
    // trimming chord parts would erase; accept it as the key itself.
    let key = if raw == " " {
        " ".to_owned()
    } else {
        let parts: Vec<&str> = raw.split('+').map(str::trim).collect();
        if parts.iter().any(|part| part.is_empty()) {
            return Err(unknown());
        }
        let (key_part, chord) = parts.split_last().ok_or_else(unknown)?;
        for part in chord {
            let modifier = match part.to_ascii_lowercase().as_str() {
                "alt" | "option" => "Alt",
                "control" | "ctrl" => "Control",
                "meta" | "cmd" | "command" => "Meta",
                "shift" => "Shift",
                _ => return Err(unknown()),
            };
            if modifiers.contains(&modifier) {
                return Err(unknown());
            }
            modifiers.push(modifier);
        }
        if key_part.chars().count() == 1 {
            if key_part.chars().any(char::is_control) {
                return Err(unknown());
            }
            (*key_part).to_owned()
        } else if let Some(named) = NAMED_KEYS
            .iter()
            .find(|name| name.eq_ignore_ascii_case(key_part))
        {
            if *named == "Space" {
                " ".to_owned()
            } else {
                (*named).to_owned()
            }
        } else if let Some(number) = key_part
            .strip_prefix(['F', 'f'])
            .and_then(|rest| rest.parse::<u32>().ok())
            .filter(|number| (1..=12).contains(number))
            // `F01` is not a key name the GUI parser accepts either.
            .filter(|number| key_part.len() == 1 + number.to_string().len())
        {
            format!("F{number}")
        } else {
            return Err(unknown());
        }
    };
    args["key"] = serde_json::json!(key);
    args["modifiers"] = serde_json::json!(modifiers);
    Ok(())
}

/// Validate one agent action and return the normalized arguments the page
/// script receives (deltas and limits clamped, drag endpoints unified).
/// Pure and synchronous so it is unit-testable without a guest.
fn validate_agent_args(action: &str, args: &serde_json::Value) -> Result<serde_json::Value> {
    if !AGENT_ACTIONS.contains(&action) {
        return Err("Unknown browser operation.".into());
    }
    if !args.is_object() {
        return Err("Browser arguments must be an object.".into());
    }
    // Uploads carry base64 file bodies; everything else stays small.
    let cap = if matches!(action, "upload" | "drop") {
        MAX_UPLOAD_BASE64_CHARS + 64 * 1024
    } else {
        64 * 1024
    };
    if args.to_string().len() > cap {
        return Err("Browser input is too large.".into());
    }
    let mut args = args.clone();
    match action {
        "scroll" => {
            for key in ["deltaX", "deltaY"] {
                if let Some(value) = args.get(key) {
                    let delta = value
                        .as_f64()
                        .filter(|delta| delta.is_finite())
                        .ok_or_else(|| format!("{key} must be a number."))?;
                    args[key] = serde_json::json!(delta.clamp(-10_000.0, 10_000.0));
                }
            }
            if args.get("ref").is_some() || args.get("selector").is_some() {
                require_target(&args)?;
            }
        }
        "hover" => require_target(&args)?,
        "select" => {
            require_target(&args)?;
            let values = args
                .get("values")
                .and_then(serde_json::Value::as_array)
                .filter(|values| !values.is_empty() && values.len() <= 100)
                .ok_or("Provide between 1 and 100 option values.")?;
            if values
                .iter()
                .any(|value| value.as_str().is_none_or(|value| value.chars().count() > 2048))
            {
                return Err("Option values must be text of at most 2048 characters.".into());
            }
        }
        "check" => {
            require_target(&args)?;
            if let Some(checked) = args.get("checked") {
                if !checked.is_boolean() {
                    return Err("checked must be true or false.".into());
                }
            }
        }
        "drag" => {
            for (key, alias) in [("from", "fromRef"), ("to", "toRef")] {
                let target = arg_str(&args, key)
                    .or_else(|| arg_str(&args, alias))
                    .filter(|target| !target.is_empty() && target.chars().count() <= 2048)
                    .ok_or("Drag needs from and to element refs.")?
                    .to_owned();
                args[key] = serde_json::json!(target);
            }
        }
        "console" => {
            if let Some(level) = args.get("level") {
                match level.as_str() {
                    Some("debug" | "log" | "info" | "warn" | "warning" | "error") => {}
                    _ => {
                        return Err(
                            "level must be debug, log, info, warn or error.".into()
                        )
                    }
                }
            }
            // The guest buffer holds 200; the schema allows asking for 500.
            clamp_arg(&mut args, "limit", 1, 200)?;
        }
        "press" => validate_press_args(&mut args)?,
        "download_stat" => {
            let paths = args
                .get("paths")
                .and_then(serde_json::Value::as_array)
                .filter(|paths| paths.len() <= 200)
                .ok_or("paths must be an array of at most 200.")?;
            if paths.iter().any(|path| {
                path.as_str()
                    .is_none_or(|path| path.chars().count() > 4096)
            }) {
                return Err("paths must be text of at most 4096 characters.".into());
            }
        }
        "download_read" => {
            match arg_str(&args, "path") {
                Some(path) if !path.is_empty() && path.chars().count() <= 4096 => {}
                _ => return Err("download_read needs a path.".into()),
            }
        }
        "network" => {
            clamp_arg(&mut args, "limit", 1, 500)?;
            if let Some(contains) = args.get("urlContains") {
                if contains
                    .as_str()
                    .is_none_or(|contains| contains.chars().count() > 500)
                {
                    return Err("urlContains must be text of at most 500 characters.".into());
                }
            }
        }
        "snapshot_content" => clamp_arg(&mut args, "maxChars", 200, 24_000)?,
        "find_content" => {
            match arg_str(&args, "text") {
                Some(text) if !text.is_empty() && text.chars().count() <= 2048 => {}
                _ => return Err("Missing text to find.".into()),
            }
        }
        "inspect" => {
            let has_target = arg_str(&args, "selector").is_some_and(|v| !v.is_empty() && v.chars().count() <= 2048)
                || arg_str(&args, "ref").is_some_and(|v| !v.is_empty() && v.chars().count() <= 64)
                || (args.get("x").is_some_and(|v| v.is_number()) && args.get("y").is_some_and(|v| v.is_number()));
            if !has_target { return Err("inspect needs selector, ref, or x/y point.".into()); }
        }
        "annotate" => {
            let targets = args.get("targets").and_then(serde_json::Value::as_array)
                .filter(|t| !t.is_empty() && t.len() <= 20)
                .ok_or("targets must be an array of 1 to 20.")?;
            if targets.iter().any(|t| serde_json::to_string(t).map_or(true, |v| v.len() > 4096)) {
                return Err("annotation targets are too large.".into());
            }
        }
        "upload" | "drop" => {
            require_target(&args)?;
            validate_files(&args)?;
        }
        _ => {}
    }
    Ok(args)
}

/// Standard base64, for the screenshot PNG. Hand-rolled because this crate
/// has no base64 dependency and one encoder does not justify adding one.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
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

/// Menu "Take a screenshot": PNG of the viewed tab (user or agent guest),
/// returned base64 for the GUI to save as a download. Explicit user action
/// from the main webview only (`guard`); the agent path keeps its own
/// epoch/incognito gate in `screenshot` below.
#[tauri::command]
pub async fn browser_screenshot(
    caller: Webview,
    app: tauri::AppHandle,
    agent: bool,
) -> Result<serde_json::Value> {
    guard(&caller)?;
    if agent {
        // Same incognito/attach gate as every other agent action.
        app.state::<BrowserState>().ensure_agent_allowed()?;
    }
    #[cfg(target_os = "linux")]
    {
        let view = if agent { agent_guest(&app)? } else { guest(&app)? };
        let (sender, receiver) = std::sync::mpsc::channel::<Result<Vec<u8>>>();
        let sender = Mutex::new(Some(sender));
        app.run_on_main_thread(move || {
            let _ = view.with_webview(move |platform| {
                use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
                platform.inner().snapshot(
                    SnapshotRegion::Visible,
                    SnapshotOptions::NONE,
                    None::<&webkit2gtk::gio::Cancellable>,
                    move |result| {
                        let png = result
                            .map_err(|error| error.to_string())
                            .and_then(|surface| {
                                let mut bytes = Vec::new();
                                surface
                                    .write_to_png(&mut bytes)
                                    .map_err(|_| "Could not encode the screenshot.".to_string())?;
                                Ok(bytes)
                            });
                        if let Ok(mut sender) = sender.lock() {
                            if let Some(sender) = sender.take() {
                                let _ = sender.send(png);
                            }
                        }
                    },
                );
            });
        })
        .map_err(|error| error.to_string())?;
        // Blocking wait off the async runtime workers.
        let png = tauri::async_runtime::spawn_blocking(move || {
            receiver
                .recv_timeout(Duration::from_secs(10))
                .map_err(|_| "The browser did not answer in time.".to_string())?
        })
        .await
        .map_err(|error| error.to_string())??;
        if png.len() > MAX_SCREENSHOT_BYTES {
            return Err("Screenshot is too large (over 5 MiB).".into());
        }
        Ok(serde_json::json!({
            "mime": "image/png",
            "dataBase64": base64_encode(&png),
        }))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, agent);
        Err("screenshot unavailable in native guest".into())
    }
}

/// A PNG of the visible guest. Tauri/wry expose no screenshot API; on
/// Linux the native WebKit view does (`webkit_web_view_get_snapshot`), so
/// that is used and the cairo surface is encoded as PNG. Other platforms
/// get an honest error instead of a fabricated image.
fn screenshot(app: &tauri::AppHandle, epoch: u64) -> Result<serde_json::Value> {
    // Same gate as every other agent action: no screenshot of an
    // incognito guest, on any platform. `epoch` is the caller's,
    // captured at `agent_control` entry (see `evaluate`).
    app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
    #[cfg(target_os = "linux")]
    {
        if agent_guest(app).is_err() {
            return Err("No agent browser tab is open. Call browser.tabs.open({url}) first.".into());
        }
        let (sender, receiver) = std::sync::mpsc::channel::<Result<Vec<u8>>>();
        let sender = Mutex::new(Some(sender));
        let host = app.clone();
        app.run_on_main_thread(move || {
            // Re-check at capture time, like `evaluate`: a switch to
            // incognito since the call started must not be photographed.
            let view = match host
                .state::<BrowserState>()
                .ensure_agent_epoch(epoch)
                .and_then(|()| agent_guest(&host))
            {
                Ok(view) => view,
                Err(error) => {
                    if let Ok(mut sender) = sender.lock() {
                        if let Some(sender) = sender.take() {
                            let _ = sender.send(Err(error));
                        }
                    }
                    return;
                }
            };
            let _ = view.with_webview(move |platform| {
                use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
                platform.inner().snapshot(
                    SnapshotRegion::Visible,
                    SnapshotOptions::NONE,
                    None::<&webkit2gtk::gio::Cancellable>,
                    move |result| {
                        let png = result
                            .map_err(|error| error.to_string())
                            .and_then(|surface| {
                                let mut bytes = Vec::new();
                                surface
                                    .write_to_png(&mut bytes)
                                    .map_err(|_| "Could not encode the screenshot.".to_string())?;
                                Ok(bytes)
                            });
                        if let Ok(mut sender) = sender.lock() {
                            if let Some(sender) = sender.take() {
                                let _ = sender.send(png);
                            }
                        }
                    },
                );
            });
        })
        .map_err(|error| error.to_string())?;
        let png = receiver
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| "The browser did not answer in time.".to_string())??;
        // Switched to incognito, toggled off, or switched session during
        // capture: discard.
        app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
        if png.len() > MAX_SCREENSHOT_BYTES {
            return Err("Screenshot is too large (over 5 MiB).".into());
        }
        Ok(serde_json::json!({
            "mime": "image/png",
            "dataBase64": base64_encode(&png),
        }))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, epoch);
        Err("screenshot unavailable in native guest".into())
    }
}

/// A download path the shell may stat/read: inside the downloads
/// directory (canonicalized, so `..` and symlinks cannot escape it) and
/// a regular file. Anything else is refused — the GUI only ever passes
/// paths from its own download records, so a refusal here means the
/// record is stale or forged.
fn download_file_in(dir: &Path, raw: &str) -> Option<PathBuf> {
    let dir = dir.canonicalize().ok()?;
    let path = Path::new(raw).canonicalize().ok()?;
    if path.starts_with(&dir) && path.is_file() {
        Some(path)
    } else {
        None
    }
}

fn download_stat(args: &serde_json::Value) -> serde_json::Value {
    let dir = downloads_dir();
    let files: Vec<serde_json::Value> = args
        .get("paths")
        .and_then(serde_json::Value::as_array)
        .map(|paths| {
            paths
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(|raw| {
                    let bytes = download_file_in(&dir, raw)
                        .and_then(|path| std::fs::metadata(path).ok())
                        .map(|metadata| metadata.len())
                        .unwrap_or(0);
                    serde_json::json!({ "path": raw, "bytes": bytes })
                })
                .collect()
        })
        .unwrap_or_default();
    serde_json::json!({ "files": files })
}

fn download_read(args: &serde_json::Value) -> Result<serde_json::Value> {
    let raw = arg_str(args, "path").unwrap_or_default();
    let path = download_file_in(&downloads_dir(), raw)
        .ok_or("That download is not in the downloads directory.")?;
    let metadata = std::fs::metadata(&path).map_err(|error| error.to_string())?;
    if metadata.len() > MAX_UPLOAD_BYTES as u64 {
        return Err("That download is too large to read back (over 5 MiB).".into());
    }
    let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err("That download is too large to read back (over 5 MiB).".into());
    }
    Ok(serde_json::json!({
        "bytes": bytes.len(),
        "dataBase64": base64_encode(&bytes),
    }))
}

/// Agent-facing browser control: read/find/snapshot the visible page, click,
/// type, hover, scroll, select, check, drag, upload/drop files, inspect
/// frames, console and network resource timing, screenshot (Linux), or
/// navigate (`back`, `forward`, `reload`, `stop`).
///
/// This is the only way an agent touches the guest — both the GUI
/// executor command and the loopback MCP tools call it, so the consent
/// gate ([`BrowserState::ensure_agent_allowed`]: toggle on, never
/// incognito) lives here and covers every action, screenshot and
/// upload/drop included, before any argument is validated or page
/// touched. Inputs are bounded by [`validate_agent_args`] and the page,
/// not the agent, decides what each ref or selector resolves to; no
/// agent text is ever evaluated as code.
pub fn agent_control(
    app: &tauri::AppHandle,
    action: &str,
    args: &serde_json::Value,
) -> Result<serde_json::Value> {
    // Capture the epoch once, at entry, and thread that same epoch
    // through every sub-step (evaluate, screenshot, the wait poll,
    // download stat/read): re-capturing it deeper would adopt a
    // consent/session change that happened mid-call instead of
    // cancelling the work started under the old one.
    let epoch = app.state::<BrowserState>().agent_epoch();
    agent_control_at_epoch(app, action, args, epoch)
}

fn agent_control_at_epoch(
    app: &tauri::AppHandle,
    action: &str,
    args: &serde_json::Value,
    epoch: u64,
) -> Result<serde_json::Value> {
    app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
    let mut args = validate_agent_args(action, args)?;
    if action == "screenshot" {
        return screenshot(app, epoch);
    }
    if action == "download_stat" {
        let value = download_stat(&args);
        app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
        return Ok(value);
    }
    if action == "download_read" {
        let value = download_read(&args)?;
        app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
        return Ok(value);
    }
    // Wait-for-condition, never a fixed sleep: poll the page's find until the
    // text appears or the bounded timeout expires.
    if action == "wait" {
        let needle = args.get("text").and_then(serde_json::Value::as_str).unwrap_or_default();
        let timeout = args
            .get("timeoutMs")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(10_000)
            .clamp(100, 30_000);
        let deadline = std::time::Instant::now() + Duration::from_millis(timeout);
        loop {
            // Consent off / session switch mid-wait cancels the wait
            // instead of polling the new session's page.
            app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
            // Same epoch, not a fresh capture: the poll must not adopt
            // a session switch that lands between the check above and
            // the find, and its result is re-checked before returning.
            let found = agent_control_at_epoch(
                app,
                "find",
                &serde_json::json!({ "text": needle }),
                epoch,
            )?;
            app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
            let hits = found["elements"].as_array().map_or(0, Vec::len)
                + found["text"].as_array().map_or(0, Vec::len);
            if hits > 0 {
                return Ok(serde_json::json!({ "found": needle, "hits": hits }));
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!("Timed out waiting for text: {needle}"));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    if action == "open" {
        let raw = args.get("url").and_then(serde_json::Value::as_str).unwrap_or_default();
        let status = ensure_agent_guest(app, normalize_url(raw)?, None, None)?;
        app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
        return Ok(serde_json::json!({
            "url": status.url,
            "title": status.title,
            "loading": status.loading,
            "agentTab": true,
        }));
    }
    args["action"] = serde_json::json!(action);
    let raw = evaluate(
        app,
        epoch,
        AGENT_SCRIPT.replace("__RALLY_ARGS__", &args.to_string()),
    )?;
    if raw.len() > 128 * 1024 {
        return Err("Browser result is too large.".into());
    }
    let value: serde_json::Value =
        serde_json::from_str(&raw).map_err(|_| "Could not read the browser page.".to_string())?;
    // Platform evaluate callbacks may encode the returned JSON string once.
    let value = match value.as_str() {
        Some(inner) => {
            serde_json::from_str(inner).map_err(|_| "Invalid browser result.".to_string())?
        }
        None => value,
    };
    if let Some(error) = value.get("error").and_then(serde_json::Value::as_str) {
        return Err(error.to_owned());
    }
    // `evaluate` already post-checks; this keeps the invariant at the
    // funnel's exit too, whatever path produced the value.
    app.state::<BrowserState>().ensure_agent_epoch(epoch)?;
    Ok(value)
}

/// Drive the guest from rally's own frontend (the React executor attaching
/// server browser operations to the visible pane). Same finite interface
/// and validation as the MCP tools; only the main webview may call it, so
/// guest page content can never reach it. The work blocks (page round
/// trips, wait polling), so it runs off the async runtime.
#[tauri::command]
pub async fn browser_agent_control(
    caller: Webview,
    app: tauri::AppHandle,
    action: String,
    args: serde_json::Value,
) -> Result<serde_json::Value> {
    guard(&caller)?;
    tauri::async_runtime::spawn_blocking(move || agent_control(&app, &action, &args))
        .await
        .map_err(|error| error.to_string())?
}

/// Sync the GUI's explicit agent consent and attached session into
/// shared state. Consent defaults off in the GUI (only a persisted
/// pill/menu enable turns it on) and both values start off/none here, so
/// until the GUI's mount sync lands every agent call refuses — fail
/// closed. The GUI calls this on mount, on every consent/attachment
/// change, and with `enabled: false, attached_session_id: None` on
/// unmount, so closing the pane clears the MCP gate instead of leaving
/// it on. Any change bumps the agent epoch, cancelling in-flight work
/// from the previous consent/session. Consent transitions also drive
/// the console hook in the live guest: enabling installs it, disabling
/// clears the buffer and stops buffering. Only the main webview may
/// call it, so guest content can never re-enable agent control.
#[tauri::command]
pub fn browser_agent_set_enabled(
    caller: Webview,
    app: tauri::AppHandle,
    state: tauri::State<'_, BrowserState>,
    enabled: bool,
    attached_session_id: Option<String>,
) -> Result<()> {
    guard(&caller)?;
    // An attached session without consent is meaningless; never store it.
    let attached_session_id = if enabled { attached_session_id } else { None };
    let was_enabled = state.agent_enabled.swap(enabled, Ordering::Relaxed);
    let previous_session = match state.agent_attached_session.lock() {
        Ok(mut session) => std::mem::replace(&mut *session, attached_session_id.clone()),
        Err(_) => return Err("The browser is unavailable.".into()),
    };
    if was_enabled != enabled || previous_session != attached_session_id {
        state.agent_epoch.fetch_add(1, Ordering::SeqCst);
    }
    if enabled && !was_enabled && state.profile() != INCOGNITO_PROFILE {
        eval_guest_best_effort(&app, CONSOLE_HOOK);
    }
    if !enabled && was_enabled {
        eval_guest_best_effort(&app, CONSOLE_CLEAR);
        // Off the main thread: guest creation dispatches to main while
        // holding lifecycle, so blocking here could deadlock it.
        let app = app.clone();
        std::thread::spawn(move || {
            let state = app.state::<BrowserState>();
            if let Ok(_lifecycle) = state.lifecycle.lock() {
                if !state.agent_enabled() {
                    close_agent_guest_locked(&app);
                }
            };
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f64, y: f64, width: f64, height: f64) -> BrowserBounds {
        BrowserBounds {
            x,
            y,
            width,
            height,
            viewport: None,
        }
    }

    #[test]
    fn accepts_web_urls_and_local_servers_only() {
        assert_eq!(
            normalize_url("localhost:3000/page").unwrap().as_str(),
            "http://localhost:3000/page"
        );
        assert_eq!(
            normalize_url("example.com").unwrap().as_str(),
            "https://example.com/"
        );
        assert_eq!(
            normalize_url("3000").unwrap().as_str(),
            "http://localhost:3000/"
        );
        assert_eq!(
            normalize_url("example.com:8080/page").unwrap().as_str(),
            "https://example.com:8080/page"
        );
        assert_eq!(
            normalize_url("localhostevil.example").unwrap().as_str(),
            "https://localhostevil.example/"
        );
        for input in [
            "",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "file:/etc/passwd",
            "tauri://localhost",
            "https://user:pass@example.com",
            "data:text/html,hi",
            "https://example.com\n",
        ] {
            assert!(normalize_url(input).is_err(), "{input}");
        }
    }

    #[test]
    fn status_serializes_the_frontend_contract() {
        let status = BrowserStatus {
            url: "https://example.test/".into(),
            title: "Example".into(),
            loading: true,
            can_go_back: true,
            can_go_forward: false,
            picking: false,
            profile: "work".into(),
        };
        let value = serde_json::to_value(status).unwrap();
        assert_eq!(value["url"], "https://example.test/");
        assert_eq!(value["canGoBack"], true);
        assert_eq!(value["canGoForward"], false);
        assert_eq!(value["picking"], false);
        assert_eq!(value["profile"], "work");
        assert_eq!(BrowserStatus::default().profile, "default");
    }

    #[test]
    fn a_top_right_rectangle_stays_top_right() {
        let size = tauri::LogicalSize::new(1280.0, 800.0);
        let fitted = fit(bounds(880.0, 64.0, 360.0, 500.0), size, 1.0).unwrap();
        // No y flip and no clamp to the bottom: the rectangle is unchanged and
        // its bottom edge is still in the top half of the window.
        assert_eq!(
            (fitted.x, fitted.y, fitted.width, fitted.height),
            (880.0, 64.0, 360.0, 500.0)
        );
        assert!(fitted.y + fitted.height < size.height);
    }

    #[test]
    fn oversized_bounds_clamp_at_the_top_left() {
        let size = tauri::LogicalSize::new(1280.0, 800.0);
        let fitted = fit(bounds(1200.0, 700.0, 500.0, 500.0), size, 1.0).unwrap();
        assert_eq!((fitted.x, fitted.y), (1200.0, 700.0));
        assert_eq!((fitted.width, fitted.height), (80.0, 100.0));
    }

    #[test]
    fn viewport_size_converts_css_pixels_to_logical_pixels() {
        let mut rect = bounds(100.0, 40.0, 200.0, 120.0);
        rect.viewport = Some(BrowserViewport {
            width: 640.0,
            height: 400.0,
        });
        let fitted = fit(rect, tauri::LogicalSize::new(1280.0, 800.0), 1.0).unwrap();
        assert_eq!(
            (fitted.x, fitted.y, fitted.width, fitted.height),
            (200.0, 80.0, 400.0, 240.0)
        );
    }

    #[test]
    fn native_zoom_scales_bounds_without_a_reported_viewport() {
        let fitted = fit(
            bounds(100.0, 40.0, 200.0, 120.0),
            tauri::LogicalSize::new(1280.0, 800.0),
            1.25,
        )
        .unwrap();
        assert_eq!(
            (fitted.x, fitted.y, fitted.width, fitted.height),
            (125.0, 50.0, 250.0, 150.0)
        );
    }
    #[test]
    fn actions_parse_and_validate() {
        assert_eq!(parse_action("back").unwrap(), BrowserAction::Back);
        assert_eq!(parse_action("stop").unwrap(), BrowserAction::Stop);
        assert_eq!(parse_action("zoom:1.25").unwrap(), BrowserAction::Zoom(1.25));
        assert_eq!(
            parse_action("find:hello world").unwrap(),
            BrowserAction::Find("hello world".into())
        );
        assert_eq!(parse_action("clear-data").unwrap(), BrowserAction::ClearData);
        assert_eq!(
            parse_action("clear-profile:work").unwrap(),
            BrowserAction::ClearProfile(BrowserProfile::Named("work".into()))
        );
        assert_eq!(
            parse_action("clear-profile:incognito").unwrap(),
            BrowserAction::ClearProfile(BrowserProfile::Incognito)
        );
        for bad in ["", "zoom:0", "zoom:9", "zoom:abc", "find:\u{7}", "eval:1", "clear-profile:../etc", "clear-profile:", "clear-profile:Work"] {
            assert!(parse_action(bad).is_err(), "{bad}");
        }
        assert!(parse_action(&format!("find:{}", "x".repeat(501))).is_err());
    }

    #[test]
    fn profiles_live_in_rally_data_and_incognito_has_no_directory() {
        let data = Path::new("/home/me/.local/share/rally");
        // Default keeps the original directory so existing logins survive.
        assert_eq!(
            BrowserProfile::Default.dir(data),
            Some(data.join("browser-profile"))
        );
        assert_eq!(
            BrowserProfile::Named("work".into()).dir(data),
            Some(data.join("browser-profiles").join("work"))
        );
        assert_eq!(BrowserProfile::Incognito.dir(data), None);
        assert_eq!(extensions_dir(data), data.join("browser-extensions"));
        assert_eq!(parse_profile(None).unwrap(), BrowserProfile::Default);
        assert_eq!(
            parse_profile(Some("incognito")).unwrap(),
            BrowserProfile::Incognito
        );
        for bad in ["", "../etc", "a/b", "-work", "work-", "Work", "work_x"] {
            assert!(parse_profile(Some(bad)).is_err(), "{bad}");
        }
        assert_eq!(BrowserProfile::Default.label(), "browser-guest");
        assert_eq!(
            BrowserProfile::Named("work".into()).label(),
            "browser-guest-work"
        );
    }

    #[test]
    fn macos_store_identifiers_are_stable_and_distinct_per_profile() {
        let default = BrowserProfile::Default.data_store_identifier().unwrap();
        assert_eq!(
            default,
            BrowserProfile::Default.data_store_identifier().unwrap()
        );
        assert_ne!(
            default,
            BrowserProfile::Named("work".into())
                .data_store_identifier()
                .unwrap()
        );
        assert_eq!(BrowserProfile::Incognito.data_store_identifier(), None);
    }

    #[test]
    fn xdg_download_dir_parses() {
        let home = Path::new("/home/me");
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n", home),
            Some(home.join("Downloads"))
        );
        assert_eq!(
            parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"/mnt/files\"\n", home),
            Some(PathBuf::from("/mnt/files"))
        );
        assert_eq!(parse_xdg_download_dir("XDG_DESKTOP_DIR=\"$HOME/Desktop\"\n", home), None);
    }

    #[test]
    fn download_destination_stays_in_dir_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("rally-browser-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(
            unique_destination(&dir, "../../etc/passwd"),
            dir.join("passwd")
        );
        std::fs::write(dir.join("report.pdf"), b"x").unwrap();
        assert_eq!(
            unique_destination(&dir, "report.pdf"),
            dir.join("report (1).pdf")
        );
        assert_eq!(unique_destination(&dir, ""), dir.join("download"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn script(code: &str, matches: &[&str]) -> BrowserUserScriptInput {
        BrowserUserScriptInput {
            code: code.into(),
            matches: matches.iter().map(|pattern| pattern.to_string()).collect(),
        }
    }

    #[test]
    fn user_scripts_are_capped_wrapped_and_origin_scoped() {
        assert_eq!(user_script_source(None).unwrap(), None);
        // No patterns: dropped, never widened to every site.
        assert_eq!(
            user_script_source(Some(vec![script("document.title = 'x'", &[])]))
                .unwrap(),
            None
        );
        let source = user_script_source(Some(vec![script(
            "document.title = 'x'",
            &["*.example.com", "http://localhost:3000"],
        )]))
        .unwrap()
        .unwrap();
        assert!(source.contains("(function () { try {"));
        assert!(source.contains("__rallyScoped"));
        assert!(source.contains(r#""host":"*.example.com""#));
        assert!(source.contains(r#""port":3000"#));
        assert!(source.contains("document.title = 'x'"));
        // The guard runs before the script body.
        assert!(source.find("__rallyScoped").unwrap() < source.find("document.title").unwrap());
        assert!(user_script_source(Some(vec![script(
            &"x".repeat(64 * 1024 + 1),
            &["example.com"]
        )]))
        .is_err());
        assert!(user_script_source(Some(
            (0..21).map(|_| script("x", &["example.com"])).collect()
        ))
        .is_err());
        assert!(user_script_source(Some(vec![script("x", &["not a host"])])).is_err());
    }

    #[test]
    fn match_patterns_parse_the_shared_grammar() {
        assert_eq!(
            parse_match_pattern("*").unwrap(),
            MatchPattern {
                scheme: None,
                host: "*".into(),
                port: None
            }
        );
        assert_eq!(
            parse_match_pattern("HTTPS://*.Example.com/*").unwrap(),
            MatchPattern {
                scheme: Some("https".into()),
                host: "*.example.com".into(),
                port: None
            }
        );
        assert_eq!(
            parse_match_pattern("localhost:3000").unwrap().port,
            Some(3000)
        );
        assert_eq!(
            parse_match_pattern("[::1]:5173").unwrap().host,
            "[::1]"
        );
        for bad in [
            "",
            "example.com/path",
            "ftp://example.com",
            "user@example.com",
            "*example.com",
            "example..com",
            "-example.com",
            "example.com:0",
            "example.com:99999",
            "exam ple.com",
        ] {
            assert!(parse_match_pattern(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn agent_actions_are_a_finite_list_without_evaluate() {
        for action in [
            "read", "hover", "scroll", "select", "check", "drag", "frames", "console",
            "network", "snapshot_content", "find_content", "upload", "drop", "screenshot",
        ] {
            assert!(AGENT_ACTIONS.contains(&action), "{action}");
            // The page script implements every action Rust accepts.
            assert!(AGENT_SCRIPT.contains(&format!("'{action}'")), "{action}");
        }
        for bad in ["evaluate", "eval", "run", "tabs", ""] {
            assert!(validate_agent_args(bad, &serde_json::json!({})).is_err(), "{bad}");
        }
        assert!(validate_agent_args("read", &serde_json::json!([])).is_err());
        assert!(validate_agent_args("read", &serde_json::json!({})).is_ok());
    }

    #[test]
    fn agent_scroll_and_limits_clamp() {
        let args = validate_agent_args(
            "scroll",
            &serde_json::json!({ "deltaX": -99999, "deltaY": 250.5 }),
        )
        .unwrap();
        assert_eq!(args["deltaX"], -10_000.0);
        assert_eq!(args["deltaY"], 250.5);
        assert!(validate_agent_args("scroll", &serde_json::json!({ "deltaY": "down" })).is_err());
        let args = validate_agent_args("console", &serde_json::json!({ "limit": 500 })).unwrap();
        assert_eq!(args["limit"], 200);
        assert!(validate_agent_args("console", &serde_json::json!({ "level": "debug" })).is_ok());
        assert!(validate_agent_args("console", &serde_json::json!({ "level": "trace" })).is_err());
        assert!(validate_agent_args("console", &serde_json::json!({ "level": "warn" })).is_ok());
        let args = validate_agent_args("network", &serde_json::json!({ "limit": 0 })).unwrap();
        assert_eq!(args["limit"], 1);
        let args = validate_agent_args(
            "snapshot_content",
            &serde_json::json!({ "maxChars": 999999 }),
        )
        .unwrap();
        assert_eq!(args["maxChars"], 24_000);
    }

    #[test]
    fn agent_element_actions_validate_targets_and_values() {
        assert!(validate_agent_args("hover", &serde_json::json!({})).is_err());
        assert!(validate_agent_args("hover", &serde_json::json!({ "ref": "e3" })).is_ok());
        assert!(validate_agent_args(
            "select",
            &serde_json::json!({ "ref": "e1", "values": ["a", "b"] })
        )
        .is_ok());
        assert!(validate_agent_args(
            "select",
            &serde_json::json!({ "ref": "e1", "values": [] })
        )
        .is_err());
        assert!(validate_agent_args(
            "select",
            &serde_json::json!({ "ref": "e1", "values": vec!["x"; 100] })
        )
        .is_ok());
        assert!(validate_agent_args(
            "select",
            &serde_json::json!({ "ref": "e1", "values": vec!["x"; 101] })
        )
        .is_err());
        assert!(validate_agent_args(
            "select",
            &serde_json::json!({ "ref": "e1", "values": ["x".repeat(2048)] })
        )
        .is_ok());
        assert!(validate_agent_args(
            "select",
            &serde_json::json!({ "ref": "e1", "values": ["x".repeat(2049)] })
        )
        .is_err());
        assert!(validate_agent_args(
            "select",
            &serde_json::json!({ "ref": "e1", "values": [1] })
        )
        .is_err());
        assert!(validate_agent_args(
            "check",
            &serde_json::json!({ "ref": "e2", "checked": true })
        )
        .is_ok());
        assert!(validate_agent_args(
            "check",
            &serde_json::json!({ "ref": "e2", "checked": "yes" })
        )
        .is_err());
        let args = validate_agent_args(
            "drag",
            &serde_json::json!({ "fromRef": "e1", "toRef": "e2" }),
        )
        .unwrap();
        assert_eq!(args["from"], "e1");
        assert_eq!(args["to"], "e2");
        assert!(validate_agent_args("drag", &serde_json::json!({ "from": "e1" })).is_err());
        assert!(validate_agent_args("find_content", &serde_json::json!({ "text": "" })).is_err());
        assert!(validate_agent_args("find_content", &serde_json::json!({ "text": "hi" })).is_ok());
        assert!(validate_agent_args(
            "find_content",
            &serde_json::json!({ "text": "x".repeat(2048) })
        )
        .is_ok());
        assert!(validate_agent_args(
            "find_content",
            &serde_json::json!({ "text": "x".repeat(2049) })
        )
        .is_err());
    }

    #[test]
    fn agent_upload_files_are_bounded_and_well_formed() {
        let ok = serde_json::json!({
            "ref": "e1",
            "files": [{ "name": "a.txt", "mime": "text/plain", "dataBase64": "aGk=" }]
        });
        assert!(validate_agent_args("upload", &ok).is_ok());
        assert!(validate_agent_args("drop", &ok).is_ok());
        for bad in [
            serde_json::json!({ "ref": "e1", "files": [] }),
            serde_json::json!({ "ref": "e1", "files": [{ "name": "a", "dataBase64": "!!!" }] }),
            serde_json::json!({ "ref": "e1", "files": [{ "name": "a", "dataBase64": "aGk===" }] }),
            serde_json::json!({ "ref": "e1", "files": [{ "name": "a\nb", "dataBase64": "aGk=" }] }),
            serde_json::json!({ "files": [{ "name": "a", "dataBase64": "aGk=" }] }),
        ] {
            assert!(validate_agent_args("upload", &bad).is_err(), "{bad}");
        }
        let many = serde_json::json!({
            "ref": "e1",
            "files": vec![serde_json::json!({ "name": "a", "dataBase64": "aGk=" }); 11]
        });
        assert!(validate_agent_args("upload", &many).is_err());
        // One byte past the decoded cap, in otherwise valid base64.
        let huge = serde_json::json!({
            "ref": "e1",
            "files": [{ "name": "big", "dataBase64": "A".repeat(MAX_UPLOAD_BASE64_CHARS + 4) }]
        });
        assert!(validate_agent_args("upload", &huge).is_err());
    }

    #[test]
    fn agent_control_defaults_to_disabled_until_the_gui_syncs() {
        // Fail closed: the MCP server spawns before the GUI mounts and
        // syncs its stored toggle, so a stored "off" must never be
        // overridden at startup. The screenshot cap stays at 5 MiB.
        let state = BrowserState::default();
        assert!(!state.agent_enabled());
        assert!(state.ensure_agent_allowed().is_err());
        assert_eq!(MAX_SCREENSHOT_BYTES, 5 * 1024 * 1024);
    }

    #[test]
    fn agent_control_refuses_in_incognito_even_when_enabled() {
        // The gate every agent path funnels through (GUI executor and
        // MCP, screenshot/upload included): incognito refuses with a
        // clear error regardless of the consent toggle, and a disabled
        // toggle refuses in a normal profile.
        let state = BrowserState::default();
        state.agent_enabled.store(true, Ordering::Relaxed);
        assert!(state.ensure_agent_allowed().is_ok());
        *state.active_profile.lock().unwrap() = INCOGNITO_PROFILE.into();
        assert_eq!(
            state.ensure_agent_allowed().unwrap_err(),
            "Agent browser never attaches in incognito"
        );
        *state.active_profile.lock().unwrap() = DEFAULT_PROFILE.into();
        state.agent_enabled.store(false, Ordering::Relaxed);
        assert!(state.ensure_agent_allowed().is_err());
    }

    #[test]
    fn agent_attached_session_defaults_to_none_and_epoch_cancels() {
        // MCP scope: no attached session until the GUI syncs one, and an
        // epoch bump (consent/session change) cancels in-flight work.
        let state = BrowserState::default();
        assert_eq!(state.agent_attached_session(), None);
        state.agent_enabled.store(true, Ordering::Relaxed);
        let epoch = state.agent_epoch();
        assert!(state.ensure_agent_epoch(epoch).is_ok());
        state.agent_epoch.fetch_add(1, Ordering::SeqCst);
        assert!(state.ensure_agent_epoch(epoch).is_err());
        *state.agent_attached_session.lock().unwrap() = Some("ses_1".into());
        assert_eq!(state.agent_attached_session().as_deref(), Some("ses_1"));
    }

    #[test]
    fn download_file_in_stays_inside_the_downloads_directory() {
        let dir = std::env::temp_dir().join(format!(
            "rally-download-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inside = dir.join("file.txt");
        std::fs::write(&inside, b"hello").unwrap();
        assert_eq!(
            download_file_in(&dir, inside.to_str().unwrap()),
            Some(inside.canonicalize().unwrap())
        );
        // Escapes and missing files are refused, never stat/read.
        let escape = dir.join("../outside.txt");
        assert_eq!(download_file_in(&dir, escape.to_str().unwrap()), None);
        assert_eq!(
            download_file_in(&dir, dir.join("missing.txt").to_str().unwrap()),
            None
        );
        assert_eq!(download_file_in(&dir, "/etc/passwd"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_agent_args_bounds_press_console_network_and_downloads() {
        assert!(validate_agent_args(
            "press",
            &serde_json::json!({ "key": "a", "modifiers": ["Control"] })
        )
        .is_ok());
        assert!(validate_agent_args(
            "press",
            &serde_json::json!({ "key": "a", "modifiers": ["Hyper"] })
        )
        .is_err());
        assert!(validate_agent_args("press", &serde_json::json!({ "key": "" })).is_err());
        // Chords normalize to key + modifiers, like the GUI parser.
        let chord =
            validate_agent_args("press", &serde_json::json!({ "key": "Control+A" })).unwrap();
        assert_eq!(chord["key"], "A");
        assert_eq!(chord["modifiers"], serde_json::json!(["Control"]));
        let chord =
            validate_agent_args("press", &serde_json::json!({ "key": "ctrl+shift+f5" })).unwrap();
        assert_eq!(chord["key"], "F5");
        assert_eq!(chord["modifiers"], serde_json::json!(["Control", "Shift"]));
        let named =
            validate_agent_args("press", &serde_json::json!({ "key": "shift+tab" })).unwrap();
        assert_eq!(named["key"], "Tab");
        assert_eq!(named["modifiers"], serde_json::json!(["Shift"]));
        let space =
            validate_agent_args("press", &serde_json::json!({ "key": "Space" })).unwrap();
        assert_eq!(space["key"], " ");
        // The GUI form: literal space plus a separate modifiers array.
        assert!(validate_agent_args(
            "press",
            &serde_json::json!({ "key": " ", "modifiers": ["Shift"] })
        )
        .is_ok());
        // Unknown keys/chords refuse instead of dispatching a
        // meaningless event (the MCP path has no GUI parser in front).
        for bad in [
            "Banana",
            "Control+Banana",
            "Hyper+A",
            "Control+Control+A",
            "Ctrl+Control+A",
            "Control+",
            "+A",
            "Control",
            "F13",
            "F0",
            "F01",
        ] {
            assert!(
                validate_agent_args("press", &serde_json::json!({ "key": bad })).is_err(),
                "{bad}"
            );
        }
        assert!(validate_agent_args(
            "press",
            &serde_json::json!({ "key": "a", "modifiers": ["Control", "Control"] })
        )
        .is_err());
        let console = validate_agent_args(
            "console",
            &serde_json::json!({ "level": "debug", "limit": 500 }),
        )
        .unwrap();
        assert_eq!(console["limit"], 200);
        let network =
            validate_agent_args("network", &serde_json::json!({ "limit": 9999 })).unwrap();
        assert_eq!(network["limit"], 500);
        assert!(validate_agent_args(
            "download_stat",
            &serde_json::json!({ "paths": ["/tmp/a"] })
        )
        .is_ok());
        assert!(validate_agent_args("download_read", &serde_json::json!({})).is_err());
    }

    #[test]
    fn base64_encode_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"\x89PNG"), "iVBORw==");
    }

    #[test]
    fn download_event_serializes_the_frontend_contract() {
        let event = BrowserDownloadEvent {
            state: "finished".into(),
            url: "https://example.test/file.pdf".into(),
            path: "/home/me/Downloads/file.pdf".into(),
            size: Some(1234),
        };
        let value = serde_json::to_value(event).unwrap();
        assert_eq!(value["state"], "finished");
        assert_eq!(value["path"], "/home/me/Downloads/file.pdf");
        assert_eq!(value["size"], 1234);
    }
}
