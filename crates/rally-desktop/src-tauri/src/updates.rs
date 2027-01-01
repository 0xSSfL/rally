//! Desktop auto-updates from rally's GitHub releases, verified against the
//! release's `SHA256SUMS` (the same trust anchor as `rally upgrade`; there is
//! deliberately no signing key and no Tauri updater plugin).
//!
//! Policy, by install kind:
//! - **AppImage** (`$APPIMAGE` set by the AppImage runtime): download the new
//!   AppImage next to the running one, verify size + SHA-256 against
//!   `SHA256SUMS` (and GitHub's asset digest when present), keep a rollback
//!   copy of the old file, then atomically rename the new file over it. The
//!   old file is never deleted without that rollback copy, and nothing is
//!   replaced silently — the frontend only calls install after the user
//!   confirms, and offers a restart afterwards.
//! - **deb / rpm** (the executable is owned by dpkg/rpm): never run sudo from
//!   the app. The status carries a copyable command that downloads the
//!   package, checks it against `SHA256SUMS`, and installs it; the user runs
//!   it in their own terminal.
//! - **Anything else** (dev build, unknown layout): manual download guidance.
//!
//! The install command takes no arguments from the webview: it re-fetches the
//! latest release itself and only ever downloads the exact expected asset
//! name from the exact expected `github.com/0xSSfL/rally` release URL, so a
//! compromised or buggy frontend cannot point it at another file.

use std::cmp::Ordering;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use sha2::Digest;
use tauri::{AppHandle, Emitter, State};

const API_LATEST: &str = "https://api.github.com/repos/0xSSfL/rally/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/0xSSfL/rally/releases";
const DOWNLOAD_PREFIX: &str = "https://github.com/0xSSfL/rally/releases/download";
/// Refuse absurd downloads before writing anything (the real AppImage is
/// ~84 MB; this only guards against a broken or hostile asset size).
const MAX_ASSET_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_SUMS_BYTES: u64 = 1024 * 1024;

/// State shared with the frontend commands: where an update installed this
/// session landed (restart is only offered for that file), and a guard so
/// two installs never run at once.
#[derive(Default)]
pub struct UpdateState {
    installed: Mutex<Option<PathBuf>>,
    busy: AtomicBool,
}

// ---------------------------------------------------------------------------
// versions

/// Parse `[v]MAJOR.MINOR.PATCH[-prerelease][+build]` into comparable parts.
/// Build metadata is ignored for precedence, as in semver, but it is still
/// validated: a tag is interpolated into URLs and the copyable install
/// command, so no part of it may carry shell/awk/URL metacharacters.
fn parse_version(input: &str) -> Option<((u64, u64, u64), Vec<String>)> {
    let s = input.trim().strip_prefix('v').unwrap_or(input.trim());
    let (s, build) = match s.split_once('+') {
        Some((s, build)) => (s, Some(build)),
        None => (s, None),
    };
    if let Some(build) = build {
        if build
            .split('.')
            .any(|id| id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        {
            return None;
        }
    }
    let (core, pre) = match s.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (s, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut nums = [0u64; 3];
    for (slot, part) in nums.iter_mut().zip(&parts) {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    let pre: Vec<String> = match pre {
        None => Vec::new(),
        Some(pre) => {
            let ids: Vec<&str> = pre.split('.').collect();
            if ids
                .iter()
                .any(|id| id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            {
                return None;
            }
            ids.into_iter().map(String::from).collect()
        }
    };
    Some(((nums[0], nums[1], nums[2]), pre))
}

/// Semver precedence: a pre-release sorts before its release; numeric
/// identifiers compare numerically and before alphanumeric ones.
fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (core_a, pre_a) = parse_version(a)?;
    let (core_b, pre_b) = parse_version(b)?;
    match core_a.cmp(&core_b) {
        Ordering::Equal => {}
        other => return Some(other),
    }
    match (pre_a.is_empty(), pre_b.is_empty()) {
        (true, true) => return Some(Ordering::Equal),
        (true, false) => return Some(Ordering::Greater),
        (false, true) => return Some(Ordering::Less),
        (false, false) => {}
    }
    for (x, y) in pre_a.iter().zip(&pre_b) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(nx), Ok(ny)) => nx.cmp(&ny),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return Some(ord);
        }
    }
    Some(pre_a.len().cmp(&pre_b.len()))
}

fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

// ---------------------------------------------------------------------------
// install kind

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InstallKind {
    AppImage,
    Deb,
    Rpm,
    Manual,
}

impl InstallKind {
    fn as_str(self) -> &'static str {
        match self {
            InstallKind::AppImage => "appimage",
            InstallKind::Deb => "deb",
            InstallKind::Rpm => "rpm",
            InstallKind::Manual => "manual",
        }
    }

    /// The release asset for this kind (`rally-desktop-<tag>-linux-x64.*`,
    /// the naming contract in `.github/workflows/release.yml`). Manual
    /// installs are pointed at the portable AppImage.
    fn asset_name(self, tag: &str) -> String {
        let ext = match self {
            InstallKind::Deb => "deb",
            InstallKind::Rpm => "rpm",
            InstallKind::AppImage | InstallKind::Manual => "AppImage",
        };
        format!("rally-desktop-{tag}-linux-x64.{ext}")
    }
}

/// Classify a non-AppImage executable from package-manager ownership.
/// Only system locations are probed in production; a dev build under a
/// home directory is manual even if dpkg happens to know a path like it.
fn classify(exe: &Path, dpkg_owns: bool, rpm_owns: bool) -> InstallKind {
    if !exe.starts_with("/usr") {
        return InstallKind::Manual;
    }
    if dpkg_owns {
        InstallKind::Deb
    } else if rpm_owns {
        InstallKind::Rpm
    } else {
        InstallKind::Manual
    }
}

fn package_owns(tool: &str, args: &[&str], exe: &Path) -> bool {
    std::process::Command::new(tool)
        .args(args)
        .arg(exe)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// How this copy of the desktop app was installed, and the file an AppImage
/// update would replace.
fn detect_install() -> (InstallKind, Option<PathBuf>) {
    if let Some(appimage) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(appimage);
        if path.is_file() {
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            return (InstallKind::AppImage, Some(path));
        }
    }
    let exe = std::env::current_exe()
        .ok()
        .and_then(|exe| std::fs::canonicalize(&exe).ok().or(Some(exe)));
    match exe {
        Some(exe) if exe.starts_with("/usr") => {
            let kind = classify(
                &exe,
                package_owns("dpkg", &["-S"], &exe),
                package_owns("rpm", &["-qf"], &exe),
            );
            (kind, Some(exe))
        }
        other => (InstallKind::Manual, other),
    }
}

// ---------------------------------------------------------------------------
// GitHub release

#[derive(Clone, Debug)]
struct Asset {
    name: String,
    url: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Clone, Debug)]
struct Release {
    tag: String,
    version: String,
    page: String,
    notes: Option<String>,
    published_at: Option<String>,
    assets: Vec<Asset>,
}

impl Release {
    fn asset(&self, name: &str) -> Option<&Asset> {
        self.assets.iter().find(|asset| asset.name == name)
    }
}

/// The only URL an asset may be downloaded from: the exact file in the exact
/// release of the exact repository. Anything else is refused, never fetched.
fn expected_asset_url(tag: &str, name: &str) -> String {
    format!("{DOWNLOAD_PREFIX}/{tag}/{name}")
}

fn parse_release(body: &serde_json::Value) -> Result<Release, String> {
    let text = |key: &str| body.get(key).and_then(|v| v.as_str()).map(String::from);
    let tag = text("tag_name").ok_or("The latest release has no tag.")?;
    if parse_version(&tag).is_none() {
        return Err(format!("The latest release tag {tag} is not a version."));
    }
    let version = tag.trim_start_matches('v').to_string();
    let page = text("html_url")
        .filter(|url| url.starts_with(&format!("{RELEASES_PAGE}/")))
        .unwrap_or_else(|| format!("{RELEASES_PAGE}/tag/{tag}"));
    let notes = text("body")
        .map(|body| body.trim().chars().take(4000).collect::<String>())
        .filter(|body| !body.is_empty());
    let assets = body
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    Some(Asset {
                        name: item.get("name")?.as_str()?.to_string(),
                        url: item.get("browser_download_url")?.as_str()?.to_string(),
                        size: item.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                        digest: item
                            .get("digest")
                            .and_then(|v| v.as_str())
                            .and_then(|d| d.strip_prefix("sha256:"))
                            .map(|d| d.to_ascii_lowercase()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Release {
        tag,
        version,
        page,
        notes,
        published_at: text("published_at"),
        assets,
    })
}

fn http_client() -> Result<reqwest::blocking::Client, String> {
    // HTTPS-only redirects: GitHub asset downloads redirect to a signed CDN
    // URL, but a downgrade to plain HTTP is never followed.
    let redirect = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 || attempt.url().scheme() != "https" {
            attempt.stop()
        } else {
            attempt.follow()
        }
    });
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        // Same TLS trust as `rally upgrade` (rally_util::http): webpki roots
        // plus the system store / NODE_EXTRA_CA_CERTS, so corporate or
        // locally-installed CAs work the same in both updaters. Integrity
        // never rests on TLS alone — SHA256SUMS verification follows.
        .use_preconfigured_tls(
            rally_util::http::Trust::global().client_config(&[b"http/1.1"]),
        )
        // Same proxy rules as every other rally HTTP client
        // (rally_util::http::client_builder): honour http(s)_proxy /
        // NO_PROXY from the environment instead of reqwest's own reading.
        .proxy(reqwest::Proxy::custom(|url| {
            rally_util::proxy::fetch_proxy(&rally_util::proxy::process_env, url)
        }))
        .redirect(redirect)
        .user_agent(format!("rally-desktop/{}", current_version()))
        .build()
        .map_err(|e| format!("Could not start the update check: {e}"))
}

fn fetch_latest(client: &reqwest::blocking::Client) -> Result<Release, String> {
    let mut request = client
        .get(API_LATEST)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .timeout(Duration::from_secs(30));
    // Same opt-in as `rally upgrade`: a token only ever goes to the fixed
    // api.github.com URL above, and lifts the anonymous rate limit.
    let token = ["GITHUB_TOKEN", "GH_TOKEN"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.trim().is_empty()));
    let has_token = token.is_some();
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = request
        .send()
        .map_err(|e| format!("Could not check for updates ({}). Check your network and try again.", e.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.trim().to_string())
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        return Err(github_error(
            status.as_u16(),
            header("x-ratelimit-remaining").as_deref(),
            header("x-ratelimit-reset").as_deref(),
            header("retry-after").as_deref(),
            has_token,
            now,
        ));
    }
    let body: serde_json::Value = response
        .json()
        .map_err(|e| format!("Could not read the release information: {}", e.without_url()))?;
    parse_release(&body)
}

/// Format a Unix epoch as `YYYY-MM-DD HH:MM UTC` (civil-date algorithm,
/// no date crate in this shell). `None` for implausible values.
fn format_epoch_utc(epoch: i64) -> Option<String> {
    if !(0..=4_102_444_800).contains(&epoch) {
        return None;
    }
    let days = epoch.div_euclid(86_400);
    let secs = epoch.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    Some(format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        secs / 3600,
        (secs % 3600) / 60
    ))
}

/// Error text for a non-success GitHub response. A rate limit is only
/// claimed when the response evidences one (HTTP 429, or 403 with
/// `x-ratelimit-remaining: 0` / a `retry-after`); the reset time quoted
/// is GitHub's own header, never a guessed wait. 401 is a token problem,
/// not a rate limit, and setting a token is only suggested when the
/// request went out without one.
fn github_error(
    status: u16,
    remaining: Option<&str>,
    reset: Option<&str>,
    retry_after: Option<&str>,
    has_token: bool,
    now_epoch: i64,
) -> String {
    if status == 404 {
        return format!("No rally release is published yet. See {RELEASES_PAGE}.");
    }
    if status == 401 {
        return if has_token {
            "GitHub rejected the token in GITHUB_TOKEN/GH_TOKEN (HTTP 401). Check that              token, or unset it to check anonymously."
                .to_string()
        } else {
            "GitHub returned HTTP 401 (unauthorized) for the update check. Try again              later, or set GITHUB_TOKEN."
                .to_string()
        };
    }
    let evidenced = status == 429
        || (status == 403 && (remaining == Some("0") || retry_after.is_some()));
    if evidenced {
        let mut message =
            "GitHub's API rate limit is reached for this address.".to_string();
        if let Some(when) = reset
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|epoch| *epoch > now_epoch)
            .and_then(format_epoch_utc)
        {
            message.push_str(&format!(" It resets at {when}; check again after that."));
        } else if let Some(secs) = retry_after.and_then(|v| v.parse::<u64>().ok()) {
            message.push_str(&format!(
                " GitHub asked to retry after {secs} seconds."
            ));
        } else if let Some(raw) = retry_after {
            message.push_str(&format!(" GitHub asked to retry after {raw}."));
        } else {
            message.push_str(" Wait, then check again.");
        }
        if !has_token {
            message.push_str(
                " Setting GITHUB_TOKEN raises the limit for future checks.",
            );
        }
        return message;
    }
    if status == 403 {
        return if has_token {
            "GitHub returned HTTP 403 for the update check, without rate-limit              headers. The token in GITHUB_TOKEN/GH_TOKEN may lack access, or GitHub              is refusing this address; try again later."
                .to_string()
        } else {
            "GitHub returned HTTP 403 for the update check, without rate-limit              headers, so this does not look like the API rate limit. Try again later."
                .to_string()
        };
    }
    format!(
        "Could not check for updates: GitHub returned HTTP {status}. Try again in a few minutes."
    )
}

// ---------------------------------------------------------------------------
// status

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    current_version: String,
    latest_version: Option<String>,
    tag: Option<String>,
    release_url: Option<String>,
    release_notes: Option<String>,
    published_at: Option<String>,
    update_available: bool,
    install_kind: String,
    install_path: Option<String>,
    asset_name: Option<String>,
    asset_size: Option<u64>,
    asset_url: Option<String>,
    /// Copyable user-run install command for deb/rpm/manual; `None` for an
    /// in-app AppImage update.
    install_command: Option<String>,
    /// The release carries a `SHA256SUMS` at the exact expected URL.
    has_checksums: bool,
    can_install_in_app: bool,
    /// Honest explanation when in-app install is not possible.
    message: Option<String>,
}

/// The user-run command for kinds the app must not install itself. URLs are
/// only embedded after exact-match validation against the expected release
/// URL, and single-quoted; the asset name is built by us, never taken from
/// the API response.
fn install_command(kind: InstallKind, release: &Release) -> Option<String> {
    let name = kind.asset_name(&release.tag);
    let asset = release.asset(&name)?;
    let sums = release.asset("SHA256SUMS")?;
    if asset.url != expected_asset_url(&release.tag, &name)
        || sums.url != expected_asset_url(&release.tag, "SHA256SUMS")
    {
        return None;
    }
    // Verify exactly this package's entry: `sha256sum -c SHA256SUMS
    // --ignore-missing` can pass on other files' entries alone when this
    // package's line is absent, so extract the one line whose filename
    // field is exactly the asset (plain or `*`-prefixed binary mode) and
    // check only that — no matching line means sha256sum fails on empty
    // input, and `curl --fail` means an HTTP error page is never saved
    // as the package. The asset name is built by us from a validated
    // version tag, so it carries no shell or awk metacharacters.
    let download = format!(
        "curl --fail -LO '{}' && curl --fail -LO '{}' && \
         awk '$2 == \"{name}\" || $2 == \"*{name}\"' SHA256SUMS | sha256sum -c -",
        asset.url, sums.url
    );
    Some(match kind {
        InstallKind::Deb => format!("{download} && sudo apt install './{name}'"),
        InstallKind::Rpm => format!("{download} && sudo dnf install './{name}'"),
        InstallKind::Manual => format!("{download} && chmod +x '{name}'"),
        InstallKind::AppImage => return None,
    })
}

fn status_for(release: &Release, kind: InstallKind, path: Option<PathBuf>) -> UpdateStatus {
    let current = current_version();
    let update_available =
        compare_versions(&release.version, current) == Some(Ordering::Greater);
    let name = kind.asset_name(&release.tag);
    let asset = release.asset(&name);
    let asset_ok = asset.is_some_and(|a| a.url == expected_asset_url(&release.tag, &name));
    let has_checksums = release
        .asset("SHA256SUMS")
        .is_some_and(|a| a.url == expected_asset_url(&release.tag, "SHA256SUMS"));
    let size_sane = asset.is_some_and(|a| a.size > 0 && a.size <= MAX_ASSET_BYTES);
    let can_install_in_app = update_available
        && kind == InstallKind::AppImage
        && asset_ok
        && has_checksums
        && size_sane;
    let message = if !update_available {
        None
    } else if asset.is_none() {
        Some(format!(
            "Release {} has no {name} download. Get it from the release page instead.",
            release.tag
        ))
    } else if !asset_ok {
        Some(
            "The release download URL is not the expected GitHub release URL, so rally \
             will not fetch it automatically. Download it from the release page and \
             check it against SHA256SUMS yourself."
                .to_string(),
        )
    } else if !has_checksums {
        Some(format!(
            "Release {} has no SHA256SUMS at the expected URL, so rally cannot verify \
             a download and will not install it automatically. Get it from the \
             release page instead.",
            release.tag
        ))
    } else if !size_sane {
        Some(format!(
            "Release {} reports an implausible size for {name}, so rally will not \
             install it automatically. Get it from the release page instead.",
            release.tag
        ))
    } else {
        match kind {
            InstallKind::AppImage => None,
            InstallKind::Deb | InstallKind::Rpm => Some(
                "rally never runs sudo itself. Run this command in your terminal; it \
                 downloads the package, verifies it against SHA256SUMS, then installs it."
                    .to_string(),
            ),
            InstallKind::Manual => Some(
                "This copy was not installed as an AppImage or system package (a dev \
                 build, for example), so rally cannot replace it in place. Download \
                 the AppImage, verify it, and run that instead."
                    .to_string(),
            ),
        }
    };
    UpdateStatus {
        current_version: current.to_string(),
        latest_version: Some(release.version.clone()),
        tag: Some(release.tag.clone()),
        release_url: Some(release.page.clone()),
        release_notes: release.notes.clone(),
        published_at: release.published_at.clone(),
        update_available,
        install_kind: kind.as_str().to_string(),
        install_path: path.map(|p| p.display().to_string()),
        asset_name: Some(name),
        asset_size: asset.map(|a| a.size).filter(|size| *size > 0),
        asset_url: asset.filter(|_| asset_ok).map(|a| a.url.clone()),
        install_command: if update_available && kind != InstallKind::AppImage {
            install_command(kind, release)
        } else {
            None
        },
        has_checksums,
        can_install_in_app,
        message,
    }
}

fn check() -> Result<UpdateStatus, String> {
    let client = http_client()?;
    let release = fetch_latest(&client)?;
    let (kind, path) = detect_install();
    Ok(status_for(&release, kind, path))
}

// ---------------------------------------------------------------------------
// AppImage install

/// The checksum `SHA256SUMS` (`sha256sum` output) lists for `name`.
fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().strip_prefix('*').unwrap_or(file.trim_start());
        (file == name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

/// AppImages are ELF executables carrying the `AI\x02` magic at offset 8.
/// Anything else is not the file we meant to install, whatever the hash said.
fn looks_like_appimage(head: &[u8]) -> bool {
    head.len() >= 11 && &head[0..4] == b"\x7fELF" && &head[8..11] == b"AI\x02"
}

fn download_bytes(
    client: &reqwest::blocking::Client,
    url: &str,
    what: &str,
    max: u64,
) -> Result<Vec<u8>, String> {
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(60))
        .send()
        .map_err(|e| format!("Could not download {what} ({}). Nothing was installed.", e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!(
            "Downloading {what} returned HTTP {}. Nothing was installed.",
            response.status().as_u16()
        ));
    }
    let mut bytes = Vec::new();
    response
        .by_ref()
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not download {what}: {e}. Nothing was installed."))?;
    if bytes.len() as u64 > max {
        return Err(format!("{what} is larger than expected. Nothing was installed."));
    }
    Ok(bytes)
}

/// Stream `url` into `staged`, hashing as we go. Returns (bytes, sha256 hex,
/// first bytes). The caller verifies and only then replaces anything.
fn download_to_file(
    client: &reqwest::blocking::Client,
    url: &str,
    staged: &Path,
    expected_size: u64,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(u64, String, Vec<u8>), String> {
    let mut response = client
        .get(url)
        .timeout(Duration::from_secs(30 * 60))
        .send()
        .map_err(|e| format!("Could not download the update ({}). Nothing was installed.", e.without_url()))?;
    if !response.status().is_success() {
        return Err(format!(
            "Downloading the update returned HTTP {}. Nothing was installed.",
            response.status().as_u16()
        ));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(staged)
        .map_err(|e| format!("Could not write {}: {e}. Nothing was installed.", staged.display()))?;
    let mut hasher = sha2::Sha256::new();
    let mut head: Vec<u8> = Vec::new();
    let mut total: u64 = 0;
    let mut buffer = [0u8; 256 * 1024];
    loop {
        let read = response
            .read(&mut buffer)
            .map_err(|e| format!("The download was interrupted: {e}. Nothing was installed."))?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > MAX_ASSET_BYTES || (expected_size > 0 && total > expected_size) {
            return Err("The download is larger than the release says. Nothing was installed.".into());
        }
        if head.len() < 16 {
            head.extend_from_slice(&buffer[..read.min(16 - head.len())]);
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])
            .map_err(|e| format!("Could not write {}: {e}. Nothing was installed.", staged.display()))?;
        progress(total, expected_size);
    }
    file.sync_all()
        .map_err(|e| format!("Could not finish writing {}: {e}. Nothing was installed.", staged.display()))?;
    Ok((total, hasher.finalize().iter().map(|b| format!("{b:02x}")).collect(), head))
}

/// A rollback path next to `target` that does not exist yet: an earlier
/// rollback copy is never overwritten or deleted.
fn rollback_path(target: &Path, current: &str) -> PathBuf {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rally-desktop".into());
    let base = target.with_file_name(format!("{name}.rollback-{current}"));
    if !base.exists() {
        return base;
    }
    for n in 2..1000 {
        let candidate = target.with_file_name(format!("{name}.rollback-{current}-{n}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    target.with_file_name(format!("{name}.rollback-{current}-{}", std::process::id()))
}

/// Keep a rollback copy of `target` (hardlink when possible — instant and
/// keeps the running inode — otherwise a synced copy), then atomically
/// rename `staged` over `target`. On any failure the original file is still
/// in place; the rollback copy, once made, is left alone.
fn replace_with_rollback(staged: &Path, target: &Path, current: &str) -> Result<PathBuf, String> {
    let rollback = rollback_path(target, current);
    if std::fs::hard_link(target, &rollback).is_err() {
        // Different filesystem or hardlinks refused: copy, and sync before
        // the rename so the rollback is real on disk, not just in cache.
        let mut from = std::fs::File::open(target)
            .map_err(|e| format!("Could not read {} for the rollback copy: {e}", target.display()))?;
        let mut to = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&rollback)
            .map_err(|e| format!("Could not create the rollback copy {}: {e}", rollback.display()))?;
        std::io::copy(&mut from, &mut to)
            .and_then(|_| to.sync_all())
            .map_err(|e| format!("Could not write the rollback copy {}: {e}", rollback.display()))?;
        if let Ok(metadata) = std::fs::metadata(target) {
            let _ = std::fs::set_permissions(&rollback, metadata.permissions());
        }
    }
    std::fs::rename(staged, target).map_err(|e| {
        format!(
            "Could not replace {}: {e}. Your current version is untouched; \
             a rollback copy is at {}.",
            target.display(),
            rollback.display()
        )
    })?;
    #[cfg(unix)]
    if let Some(dir) = target.parent() {
        if let Ok(dir_file) = std::fs::File::open(dir) {
            let _ = dir_file.sync_all();
        }
    }
    Ok(rollback)
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct UpdateProgress {
    phase: &'static str,
    downloaded: u64,
    total: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallOutcome {
    version: String,
    path: String,
    rollback_path: String,
}

fn install_appimage(app: &AppHandle) -> Result<InstallOutcome, String> {
    let (kind, path) = detect_install();
    let target = match (kind, path) {
        (InstallKind::AppImage, Some(path)) => path,
        (InstallKind::Deb | InstallKind::Rpm, _) => {
            return Err(
                "This copy was installed as a system package, so rally will not replace \
                 it itself. Use the install command in Settings → Updates."
                    .into(),
            )
        }
        _ => {
            return Err(
                "This copy is not running as an AppImage, so rally cannot replace it in \
                 place. Download the new AppImage from the release page instead."
                    .into(),
            )
        }
    };
    let client = http_client()?;
    let release = fetch_latest(&client)?;
    if compare_versions(&release.version, current_version()) != Some(Ordering::Greater) {
        return Err(format!(
            "rally {} is already the latest release; nothing to install.",
            current_version()
        ));
    }
    let name = InstallKind::AppImage.asset_name(&release.tag);
    let asset = release
        .asset(&name)
        .filter(|a| a.url == expected_asset_url(&release.tag, &name))
        .ok_or_else(|| {
            format!(
                "Release {} has no verified {name} download. Nothing was installed.",
                release.tag
            )
        })?
        .clone();
    if asset.size == 0 || asset.size > MAX_ASSET_BYTES {
        return Err(format!(
            "Release {} reports an implausible size for {name}. Nothing was installed.",
            release.tag
        ));
    }
    let sums_asset = release
        .asset("SHA256SUMS")
        .filter(|a| a.url == expected_asset_url(&release.tag, "SHA256SUMS"))
        .ok_or_else(|| {
            format!(
                "Release {} has no SHA256SUMS to verify against. Nothing was installed.",
                release.tag
            )
        })?
        .clone();

    // Fail before downloading 84 MB if the folder cannot take the new file.
    let dir = target.parent().unwrap_or(Path::new(".")).to_path_buf();
    let probe = dir.join(format!(".rally-update-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
        }
        Err(e) => {
            return Err(format!(
                "{} is not writable by this user ({e}), so the AppImage cannot be \
                 replaced in place. Move it somewhere writable, or download the new \
                 release yourself from {}.",
                dir.display(),
                release.page
            ))
        }
    }

    let sums = download_bytes(&client, &sums_asset.url, "SHA256SUMS", MAX_SUMS_BYTES)?;
    let expected = checksum_for(&String::from_utf8_lossy(&sums), &name).ok_or_else(|| {
        format!("SHA256SUMS has no entry for {name}. Nothing was installed.")
    })?;
    if let Some(digest) = &asset.digest {
        if digest != &expected {
            return Err(format!(
                "GitHub's digest for {name} disagrees with SHA256SUMS. Nothing was installed."
            ));
        }
    }

    let target_name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rally-desktop".into());
    // A killed install can leave its `.part` behind; clear only our own
    // staging pattern and only when it is over a day old, so a concurrent
    // install in another window is never disturbed.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ours = name.starts_with(&format!(".{target_name}.rally-update-"))
                && name.ends_with(".part");
            let stale = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > Duration::from_secs(24 * 60 * 60));
            if ours && stale {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let staged = dir.join(format!(
        ".{target_name}.rally-update-{}.part",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&staged);
    let emit = |phase: &'static str, downloaded: u64, total: u64| {
        let _ = app.emit(
            "rally-update-progress",
            UpdateProgress { phase, downloaded, total },
        );
    };
    emit("downloading", 0, asset.size);
    let mut last_emit: u64 = 0;
    let downloaded = download_to_file(&client, &asset.url, &staged, asset.size, &mut |done, total| {
        if done - last_emit >= 1024 * 1024 || done == total {
            last_emit = done;
            emit("downloading", done, total);
        }
    });
    let (bytes, actual, head) = match downloaded {
        Ok(result) => result,
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            return Err(e);
        }
    };
    emit("verifying", bytes, asset.size);
    // Name the actual failure: a size or format problem is not a checksum
    // mismatch, and telling the user it is sends them debugging wrongly.
    let failure = if bytes != asset.size {
        Some(format!(
            "Download size mismatch for {name}: the release says {} bytes, the \
             download has {bytes}. Nothing was installed; your current version is \
             untouched.",
            asset.size
        ))
    } else if actual != expected {
        Some(format!(
            "Checksum mismatch for {name}: SHA256SUMS says {expected}, the download \
             has {actual}. Nothing was installed; your current version is untouched."
        ))
    } else if !looks_like_appimage(&head) {
        Some(format!(
            "The download of {name} matches its checksum but is not an AppImage \
             (no ELF/AppImage header), so rally will not install it. Nothing was \
             installed; your current version is untouched."
        ))
    } else {
        None
    };
    if let Some(failure) = failure {
        let _ = std::fs::remove_file(&staged);
        return Err(failure);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&target)
            .map(|m| m.permissions().mode())
            .unwrap_or(0o755)
            | 0o111;
        // Mask to 0o777: never carry setuid/setgid/sticky into the new file.
        let _ = std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(mode & 0o777));
    }
    emit("installing", bytes, asset.size);
    let rollback = match replace_with_rollback(&staged, &target, current_version()) {
        Ok(rollback) => rollback,
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            return Err(e);
        }
    };
    emit("done", bytes, asset.size);
    Ok(InstallOutcome {
        version: release.version.clone(),
        path: target.display().to_string(),
        rollback_path: rollback.display().to_string(),
    })
}

// ---------------------------------------------------------------------------
// commands

async fn run_blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| format!("The update task failed: {e}"))?
}

/// Check GitHub for the latest release and report how this install would
/// take it. Read-only: nothing is downloaded beyond the release metadata.
#[tauri::command]
pub async fn update_check() -> Result<UpdateStatus, String> {
    run_blocking(check).await
}

/// Download, verify and install the latest AppImage over the running one,
/// keeping a rollback copy. Only ever called after the user confirms in the
/// UI; takes no arguments so the webview cannot choose the file.
const ALREADY_INSTALLED: &str = "An update was already installed this session. Restart \
    rally to run it; installing again before restarting would replace the new version \
    and lose the rollback copy of the one you are running.";

/// Claim the one install slot. Refuses when an install is running, and —
/// crucially — when one already succeeded this session: the running
/// process is still the old version, so a second install would treat the
/// just-installed file as the "current" one and its rollback would no
/// longer be the version actually running.
fn claim_install(state: &UpdateState) -> Result<(), String> {
    if state.installed.lock().is_ok_and(|installed| installed.is_some()) {
        return Err(ALREADY_INSTALLED.into());
    }
    if state.busy.swap(true, AtomicOrdering::SeqCst) {
        return Err("An update is already being installed.".into());
    }
    // Re-check under the busy flag: a previous install records itself
    // before clearing busy (see `finish_install`), so if it finished
    // between the check above and claiming busy, it is visible now.
    if state.installed.lock().is_ok_and(|installed| installed.is_some()) {
        state.busy.store(false, AtomicOrdering::SeqCst);
        return Err(ALREADY_INSTALLED.into());
    }
    Ok(())
}

/// Record a finished install and release the slot, in that order: the
/// installed marker must be visible before another caller can claim.
fn finish_install(state: &UpdateState, result: &Result<InstallOutcome, String>) {
    if let Ok(outcome) = result {
        if let Ok(mut installed) = state.installed.lock() {
            *installed = Some(PathBuf::from(&outcome.path));
        }
    }
    state.busy.store(false, AtomicOrdering::SeqCst);
}

#[tauri::command]
pub async fn update_install(
    app: AppHandle,
    state: State<'_, UpdateState>,
) -> Result<InstallOutcome, String> {
    claim_install(&state)?;
    let result = run_blocking(move || install_appimage(&app)).await;
    finish_install(&state, &result);
    result
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallInfo {
    install_kind: String,
    install_path: Option<String>,
}

/// How this copy is installed, without touching the network. The frontend
/// uses it to validate a cached update check: if the kind or path changed
/// since the check was cached (AppImage moved, package installed), the
/// cached status is stale and a fresh check runs instead.
#[tauri::command]
pub fn update_install_info() -> InstallInfo {
    let (kind, path) = detect_install();
    InstallInfo {
        install_kind: kind.as_str().to_string(),
        install_path: path.map(|p| p.display().to_string()),
    }
}

/// Restart into the AppImage installed this session. Spawns the new file
/// first and only exits once it started; a failed spawn keeps this window.
#[tauri::command]
pub fn update_restart(app: AppHandle, state: State<'_, UpdateState>) -> Result<(), String> {
    let path = state
        .installed
        .lock()
        .ok()
        .and_then(|installed| installed.clone())
        .ok_or("No update was installed this session, so there is nothing to restart into.")?;
    if !path.is_file() {
        return Err(format!(
            "The updated AppImage at {} is no longer there; restart rally yourself.",
            path.display()
        ));
    }
    std::process::Command::new(&path)
        // The new AppImage runtime sets these itself; inheriting the old
        // mount's values would point it at the previous version's files.
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("ARGV0")
        .env_remove("OWD")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start the updated rally at {}: {e}", path.display()))?;
    app.exit(0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, assets: Vec<Asset>) -> Release {
        Release {
            tag: tag.to_string(),
            version: tag.trim_start_matches('v').to_string(),
            page: format!("{RELEASES_PAGE}/tag/{tag}"),
            notes: None,
            published_at: None,
            assets,
        }
    }

    fn asset(tag: &str, name: &str) -> Asset {
        Asset {
            name: name.to_string(),
            url: expected_asset_url(tag, name),
            size: 84_000_000,
            digest: None,
        }
    }

    #[test]
    fn version_precedence() {
        assert_eq!(compare_versions("0.4.0", "0.3.0"), Some(Ordering::Greater));
        assert_eq!(compare_versions("v0.3.0", "0.3.0"), Some(Ordering::Equal));
        assert_eq!(compare_versions("0.3.0+abc1234", "0.3.0"), Some(Ordering::Equal));
        assert_eq!(compare_versions("0.4.0-beta.1", "0.4.0"), Some(Ordering::Less));
        assert_eq!(compare_versions("0.4.0-beta.2", "0.4.0-beta.10"), Some(Ordering::Less));
        assert_eq!(compare_versions("0.4.0-beta", "0.4.0-alpha.1"), Some(Ordering::Greater));
        // Build metadata with shell metacharacters is not a version: the tag
        // ends up inside the copyable install command.
        assert_eq!(
            compare_versions("v9.9.9+' ; id > /tmp/pwn ; echo '", "0.3.0"),
            None
        );
        assert_eq!(compare_versions("9.9.9+../../etc", "0.3.0"), None);
        assert_eq!(compare_versions("not-a-version", "0.3.0"), None);
        assert_eq!(compare_versions("0.3", "0.3.0"), None);
    }

    #[test]
    fn asset_names_match_the_release_contract() {
        assert_eq!(
            InstallKind::AppImage.asset_name("v0.4.0"),
            "rally-desktop-v0.4.0-linux-x64.AppImage"
        );
        assert_eq!(InstallKind::Deb.asset_name("v0.4.0"), "rally-desktop-v0.4.0-linux-x64.deb");
        assert_eq!(InstallKind::Rpm.asset_name("v0.4.0"), "rally-desktop-v0.4.0-linux-x64.rpm");
    }

    #[test]
    fn classify_only_trusts_system_locations() {
        assert_eq!(classify(Path::new("/usr/bin/rally-desktop"), true, false), InstallKind::Deb);
        assert_eq!(classify(Path::new("/usr/bin/rally-desktop"), false, true), InstallKind::Rpm);
        assert_eq!(classify(Path::new("/usr/bin/rally-desktop"), false, false), InstallKind::Manual);
        assert_eq!(
            classify(Path::new("/home/user/.local/bin/rally-desktop"), true, true),
            InstallKind::Manual
        );
    }

    #[test]
    fn install_commands_verify_before_sudo() {
        let tag = "v0.4.0";
        let rel = release(
            tag,
            vec![
                asset(tag, "rally-desktop-v0.4.0-linux-x64.deb"),
                asset(tag, "rally-desktop-v0.4.0-linux-x64.rpm"),
                asset(tag, "SHA256SUMS"),
            ],
        );
        let deb = install_command(InstallKind::Deb, &rel).unwrap();
        // Exactly this package's entry is verified, never the whole file
        // with --ignore-missing (which passes when the package's own line
        // is absent), and HTTP errors are not saved as the package.
        assert!(!deb.contains("--ignore-missing"), "{deb}");
        assert!(deb.contains("curl --fail -LO"), "{deb}");
        assert!(
            deb.contains(
                "awk '$2 == \"rally-desktop-v0.4.0-linux-x64.deb\" || \
                 $2 == \"*rally-desktop-v0.4.0-linux-x64.deb\"' SHA256SUMS | sha256sum -c -"
            ),
            "{deb}"
        );
        assert!(deb.ends_with("sudo apt install './rally-desktop-v0.4.0-linux-x64.deb'"), "{deb}");
        assert!(deb.find("sha256sum").unwrap() < deb.find("sudo").unwrap(), "{deb}");
        let rpm = install_command(InstallKind::Rpm, &rel).unwrap();
        assert!(rpm.ends_with("sudo dnf install './rally-desktop-v0.4.0-linux-x64.rpm'"), "{rpm}");
        // AppImage installs in-app, never via a shell command.
        assert_eq!(install_command(InstallKind::AppImage, &rel), None);
    }

    #[test]
    fn install_command_refuses_unexpected_urls() {
        let tag = "v0.4.0";
        let mut evil = asset(tag, "rally-desktop-v0.4.0-linux-x64.deb");
        evil.url = "https://example.invalid/rally-desktop-v0.4.0-linux-x64.deb".into();
        let rel = release(tag, vec![evil, asset(tag, "SHA256SUMS")]);
        assert_eq!(install_command(InstallKind::Deb, &rel), None);
        let status = status_for(&rel, InstallKind::Deb, None);
        assert!(!status.can_install_in_app);
        assert!(status.asset_url.is_none());
        assert!(status.message.is_some());
    }

    #[test]
    fn status_reports_no_update_for_the_current_release() {
        let tag = format!("v{}", current_version());
        let name = InstallKind::AppImage.asset_name(&tag);
        let rel = release(&tag, vec![asset(&tag, &name), asset(&tag, "SHA256SUMS")]);
        let status = status_for(&rel, InstallKind::AppImage, Some(PathBuf::from("/tmp/rally.AppImage")));
        assert!(!status.update_available);
        assert!(!status.can_install_in_app);
        assert_eq!(status.install_kind, "appimage");
    }

    #[test]
    fn checksum_lookup_matches_sha256sum_output() {
        let hash = "a".repeat(64);
        let sums = format!("{hash}  rally-desktop-v0.4.0-linux-x64.AppImage\n{} *other\n", "b".repeat(64));
        assert_eq!(
            checksum_for(&sums, "rally-desktop-v0.4.0-linux-x64.AppImage").as_deref(),
            Some(hash.as_str())
        );
        assert_eq!(checksum_for(&sums, "missing"), None);
        assert_eq!(checksum_for("not-a-hash  file\n", "file"), None);
    }

    #[test]
    fn appimage_magic_is_checked() {
        let mut head = b"\x7fELF".to_vec();
        head.extend_from_slice(&[0, 0, 0, 0]);
        head.extend_from_slice(b"AI\x02");
        assert!(looks_like_appimage(&head));
        assert!(!looks_like_appimage(b"#!/bin/sh\necho hi\n"));
        assert!(!looks_like_appimage(b"\x7fELF"));
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rally-update-test-{label}-{}-{:08x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn replace_keeps_a_rollback_and_never_overwrites_one() {
        let dir = temp_dir("replace");
        let target = dir.join("rally.AppImage");
        let staged = dir.join(".rally.AppImage.part");
        std::fs::write(&target, b"old-version").unwrap();
        std::fs::write(&staged, b"new-version").unwrap();
        let rollback = replace_with_rollback(&staged, &target, "0.3.0").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new-version");
        assert_eq!(std::fs::read(&rollback).unwrap(), b"old-version");
        assert!(!staged.exists());

        // A second update keeps the first rollback and adds its own.
        let staged2 = dir.join(".rally.AppImage.part2");
        std::fs::write(&staged2, b"newer-version").unwrap();
        let rollback2 = replace_with_rollback(&staged2, &target, "0.3.0").unwrap();
        assert_ne!(rollback, rollback2);
        assert_eq!(std::fs::read(&rollback).unwrap(), b"old-version");
        assert_eq!(std::fs::read(&rollback2).unwrap(), b"new-version");
        assert_eq!(std::fs::read(&target).unwrap(), b"newer-version");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_command_verification_fails_without_the_package_entry() {
        // Regression: with --ignore-missing this SHA256SUMS (a valid entry
        // for a *different* file, no entry for the .deb) verified fine and
        // the unverified package was installed. Run the exact verify
        // segment of the generated command in a shell.
        let tag = "v0.4.0";
        let name = "rally-desktop-v0.4.0-linux-x64.deb";
        let rel = release(tag, vec![asset(tag, name), asset(tag, "SHA256SUMS")]);
        let command = install_command(InstallKind::Deb, &rel).unwrap();
        let verify = command
            .split(" && ")
            .find(|part| part.starts_with("awk "))
            .expect("verify segment")
            .to_string();
        let dir = temp_dir("verify");
        std::fs::write(dir.join(name), b"package-bytes").unwrap();
        std::fs::write(dir.join("other.txt"), b"other").unwrap();
        let hash = |bytes: &[u8]| {
            sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let run = || {
            std::process::Command::new("sh")
                .arg("-c")
                .arg(&verify)
                .current_dir(&dir)
                .output()
                .unwrap()
                .status
                .success()
        };
        // No entry for the package: must fail even though another entry passes.
        std::fs::write(
            dir.join("SHA256SUMS"),
            format!("{}  other.txt\n", hash(b"other")),
        )
        .unwrap();
        assert!(!run(), "missing package entry must not verify");
        // Wrong hash for the package: must fail.
        std::fs::write(
            dir.join("SHA256SUMS"),
            format!("{}  {name}\n{}  other.txt\n", hash(b"tampered"), hash(b"other")),
        )
        .unwrap();
        assert!(!run(), "mismatched package hash must not verify");
        // Correct entry (binary-mode marker included): passes.
        std::fs::write(
            dir.join("SHA256SUMS"),
            format!("{} *{name}\n{}  other.txt\n", hash(b"package-bytes"), hash(b"other")),
        )
        .unwrap();
        assert!(run(), "correct package entry must verify");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn second_install_in_a_session_is_refused() {
        let state = UpdateState::default();
        claim_install(&state).unwrap();
        // While one runs, another is refused as busy.
        assert!(claim_install(&state).unwrap_err().contains("already being installed"));
        finish_install(
            &state,
            &Ok(InstallOutcome {
                version: "0.4.0".into(),
                path: "/tmp/rally.AppImage".into(),
                rollback_path: "/tmp/rally.AppImage.rollback-0.3.0".into(),
            }),
        );
        // After success the slot is free but the session is done installing.
        let err = claim_install(&state).unwrap_err();
        assert!(err.contains("already installed this session"), "{err}");
        // A failed install leaves the session able to retry.
        let state = UpdateState::default();
        claim_install(&state).unwrap();
        finish_install(&state, &Err("boom".into()));
        claim_install(&state).unwrap();
    }

    #[test]
    fn github_errors_only_claim_evidenced_rate_limits() {
        let now = 1_800_000_000;
        // 403 with quota remaining is not claimed as a rate limit.
        let msg = github_error(403, Some("42"), Some("1800003600"), None, false, now);
        assert!(msg.contains("does not look like the API rate limit"), "{msg}");
        assert!(!msg.contains("GITHUB_TOKEN"), "{msg}");
        // 403 with remaining 0: real reset time from the header, token
        // suggested only when the request had none.
        let msg = github_error(403, Some("0"), Some("1800003600"), None, false, now);
        assert!(msg.contains("rate limit is reached"), "{msg}");
        assert!(msg.contains("resets at 2027-01-15 09:00 UTC"), "{msg}");
        assert!(msg.contains("Setting GITHUB_TOKEN"), "{msg}");
        let msg = github_error(403, Some("0"), Some("1800003600"), None, true, now);
        assert!(!msg.contains("Setting GITHUB_TOKEN"), "{msg}");
        // Secondary limit: retry-after is quoted as given.
        let msg = github_error(403, Some("42"), None, Some("120"), true, now);
        assert!(msg.contains("retry after 120 seconds"), "{msg}");
        // 429 evidences a rate limit even without headers, but no reset
        // time is invented.
        let msg = github_error(429, None, None, None, true, now);
        assert!(msg.contains("rate limit is reached"), "{msg}");
        assert!(!msg.contains("resets at"), "{msg}");
        // A reset in the past is not quoted as a future wait.
        let msg = github_error(429, Some("0"), Some("1700000000"), None, true, now);
        assert!(!msg.contains("resets at"), "{msg}");
        // 401 is a token problem, never a rate limit.
        let msg = github_error(401, Some("0"), None, None, true, now);
        assert!(msg.contains("rejected the token"), "{msg}");
        assert!(!msg.contains("rate limit is reached"), "{msg}");
        assert_eq!(format_epoch_utc(0).as_deref(), Some("1970-01-01 00:00 UTC"));
        assert_eq!(format_epoch_utc(-1), None);
    }

    #[test]
    fn can_install_requires_checksums_and_sane_size() {
        // A newer tag than any plausible current version.
        let tag = "v999.0.0";
        let name = InstallKind::AppImage.asset_name(tag);
        let path = || Some(PathBuf::from("/tmp/rally.AppImage"));
        let ok = status_for(
            &release(tag, vec![asset(tag, &name), asset(tag, "SHA256SUMS")]),
            InstallKind::AppImage,
            path(),
        );
        assert!(ok.can_install_in_app && ok.has_checksums);
        let no_sums = status_for(
            &release(tag, vec![asset(tag, &name)]),
            InstallKind::AppImage,
            path(),
        );
        assert!(!no_sums.can_install_in_app && !no_sums.has_checksums);
        assert!(no_sums.message.unwrap().contains("no SHA256SUMS"));
        let mut huge = asset(tag, &name);
        huge.size = MAX_ASSET_BYTES + 1;
        let huge = status_for(
            &release(tag, vec![huge, asset(tag, "SHA256SUMS")]),
            InstallKind::AppImage,
            path(),
        );
        assert!(!huge.can_install_in_app);
        assert!(huge.message.unwrap().contains("implausible size"));
        let mut zero = asset(tag, &name);
        zero.size = 0;
        let zero = status_for(
            &release(tag, vec![zero, asset(tag, "SHA256SUMS")]),
            InstallKind::AppImage,
            path(),
        );
        assert!(!zero.can_install_in_app);
    }

    #[test]
    fn parse_release_validates_the_tag_and_page() {
        let body = serde_json::json!({
            "tag_name": "v0.4.0",
            "html_url": "https://example.invalid/evil",
            "body": "  Notes  ",
            "published_at": "2027-01-01T00:00:00Z",
            "assets": [{
                "name": "SHA256SUMS",
                "browser_download_url": "https://github.com/0xSSfL/rally/releases/download/v0.4.0/SHA256SUMS",
                "size": 716,
                "digest": format!("sha256:{}", "c".repeat(64)),
            }],
        });
        let rel = parse_release(&body).unwrap();
        assert_eq!(rel.version, "0.4.0");
        assert_eq!(rel.page, format!("{RELEASES_PAGE}/tag/v0.4.0"));
        assert_eq!(rel.notes.as_deref(), Some("Notes"));
        assert_eq!(rel.assets[0].digest.as_deref(), Some("c".repeat(64).as_str()));
        assert!(parse_release(&serde_json::json!({ "tag_name": "nightly" })).is_err());
    }
}
