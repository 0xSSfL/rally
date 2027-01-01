//! Service-mode helpers (spec 01 §7): default port, registration file, password generation.

use std::io::Write;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

fn is_release(channel: &str) -> bool {
    matches!(channel, "latest" | "dev" | "beta" | "next")
}

/// Default service port (`service-config.ts` `defaultPort`) on this platform: see
/// [`default_service_port_for`].
pub fn default_service_port(channel: &str) -> u16 {
    default_service_port_for(channel, cfg!(windows))
}

/// Default service port: `10000 + (parseInt(sha1hex("rally-" + channel)[0..8], 16) % 50000)`.
///
/// **Rally deviation:** upstream uses `0xC0DE` for release channels and `0xC0DF` for `local`. Those
/// are opencode's ports, and a running opencode holds `0xC0DE`, so inheriting them makes rally fail
/// to start its service whenever opencode is running. rally hashes its own name into the port
/// instead. On Windows a port at or above `0x8000` moves into the `0x7000` block keeping its low 12
/// bits: Windows hands out `0xC000-0xFFFF` for outgoing connections, Hyper-V and WinNAT reserve
/// blocks of that range at boot and WSL mirrored networking reserves a 4096-port block, and a
/// reserved port fails as in use while nothing listens on it. Saved ports are not migrated.
pub fn default_service_port_for(channel: &str, windows: bool) -> u16 {
    let port = channel_port(channel);
    if windows && port >= 0x8000 {
        return 0x7000 | (port & 0xfff);
    }
    port
}

fn channel_port(channel: &str) -> u16 {
    // Upstream reserves `0xC0DE` (release) and `0xC0DF` (local) for *opencode*. rally must not
    // take them: a running opencode holds `0xC0DE`, and then `rally` cannot start its service at
    // all ("port already in use"). Every channel, including the release ones, gets a port from
    // rally's own namespace instead, so the two tools never contend.
    let hex = hex_sha1(&format!("rally-{channel}"));
    let n = u64::from_str_radix(&hex[..8], 16).unwrap_or(0);
    (10_000 + n % 50_000) as u16
}

fn hex_sha1(s: &str) -> String {
    Sha1::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// `service.json` for release channels, else `service-<sanitized channel>.json`.
pub fn service_file_name(channel: &str) -> String {
    if is_release(channel) {
        return "service.json".into();
    }
    let sanitized: String = channel.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).collect();
    format!("service-{sanitized}.json")
}

/// Default registration path: `$XDG_STATE_HOME ?? ~/.local/state` + `/rally/<name>`.
///
/// rally owns its state directory: the registration goes under `rally`, never opencode's.
pub fn default_registration_path(channel: &str) -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".local").join("state"));
    base.join("rally").join(service_file_name(channel))
}

/// Discovery contract written by a running service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Rally build stamp (`0.3.0+abc1234`); absent on registrations from
    /// services that predate the handshake. Informational — identity
    /// checks keep using id/version/url/pid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    pub url: String,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

impl Registration {
    /// `{id: uuid, version, build?, url, pid, password}` for this process.
    pub fn new(version: &str, url: &str, password: &str) -> Self {
        Self {
            id: Some(uuid::Uuid::new_v4().to_string()),
            version: Some(version.into()),
            build: None,
            url: url.into(),
            pid: std::process::id(),
            password: Some(password.into()),
        }
    }

    /// Record the rally build stamp on this registration.
    pub fn with_build(mut self, build: Option<&str>) -> Self {
        self.build = build.filter(|b| !b.is_empty()).map(str::to_string);
        self
    }

    /// Same instance: id, version, url, pid equal.
    pub fn same_instance(&self, other: &Registration) -> bool {
        self.id == other.id && self.version == other.version && self.url == other.url && self.pid == other.pid
    }
}

/// Write atomically (`<file>.<id>.tmp` + rename), mode 0600.
pub fn write_registration(path: &Path, reg: &Registration) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let id = reg.id.clone().unwrap_or_else(|| "tmp".into());
    let tmp = path.with_file_name(format!(
        "{}.{id}.tmp",
        path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
    ));
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(serde_json::to_string(reg).unwrap_or_default().as_bytes())?;
    }
    std::fs::rename(&tmp, path)
}

/// Read a registration; missing or corrupt = `None`.
pub fn read_registration(path: &Path) -> Option<Registration> {
    let data = std::fs::read(path).ok()?;
    let r: Registration = serde_json::from_slice(&data).ok()?;
    (r.pid > 0).then_some(r)
}

/// Remove the registration only if it still describes `reg`.
pub fn remove_registration_if_owned(path: &Path, reg: &Registration) {
    if read_registration(path).is_some_and(|r| r.same_instance(reg) && r.password == reg.password) {
        let _ = std::fs::remove_file(path);
    }
}

/// Spawn the 5 s watchdog: resolves the returned future when the registration was replaced
/// or became unreadable (caller then shuts down).
pub async fn watch_registration(path: PathBuf, reg: Registration) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        match read_registration(&path) {
            None => {
                tracing::warn!("managed service registration check failed; shutting down");
                return;
            }
            Some(r) if !(r.same_instance(&reg) && r.password == reg.password) => {
                tracing::warn!("managed service registration replaced; shutting down");
                return;
            }
            _ => {}
        }
    }
}

/// Random 32-byte base64url password.
pub fn generate_password() -> String {
    let mut b = [0u8; 32];
    rand::fill(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_service_ports_are_stable_per_installation_channel() {
        for channel in ["latest", "dev", "beta", "next", "local"] {
            assert_eq!(default_service_port_for(channel, false), default_service_port_for(channel, false));
        }
        assert_eq!(default_service_port_for("preview-a", false), default_service_port_for("preview-a", false));
        assert_ne!(default_service_port_for("preview-a", false), default_service_port_for("preview-b", false));
    }

    /// rally must never take opencode's ports: a running opencode holds `0xC0DE`, and rally would
    /// then fail to start its own service.
    #[test]
    fn rally_does_not_take_opencodes_service_ports() {
        for channel in ["latest", "dev", "beta", "next", "local", "preview-a"] {
            let port = default_service_port_for(channel, false);
            assert_ne!(port, 0xC0DE, "{channel} took opencode's release port");
            assert_ne!(port, 0xC0DF, "{channel} took opencode's local port");
        }
    }

    #[test]
    fn managed_service_ports_on_windows_stay_below_the_ranges_windows_and_wsl_reserve() {
        assert_eq!(default_service_port_for("latest", true), 18107);
        assert_eq!(default_service_port_for("local", true), 31780);
        let ports: Vec<(u16, u16)> = (0..200)
            .map(|i| {
                let channel = format!("preview-{i}");
                (default_service_port_for(&channel, true), default_service_port_for(&channel, false))
            })
            .collect();
        assert!(ports.iter().any(|(_, linux)| *linux >= 0x8000));
        assert!(ports.iter().all(|(windows, _)| (10_000..0x8000).contains(windows)));
        assert!(ports.iter().all(|(windows, linux)| *linux >= 0x8000 || windows == linux));
    }

    #[test]
    fn ports_and_names() {
        let (latest, local) = if cfg!(windows) { (18107, 31780) } else { (18107, 48164) };
        assert_eq!(default_service_port("latest"), latest);
        assert_eq!(default_service_port("local"), local);
        let p = default_service_port("preview/a");
        assert!((10_000..60_000).contains(&p));
        assert_eq!(service_file_name("dev"), "service.json");
        assert_eq!(service_file_name("preview/a"), "service-preview-a.json");
        assert_eq!(generate_password().len(), 43);
    }

    #[test]
    fn registration_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode/service.json");
        let reg = Registration::new("1.0.0", "http://127.0.0.1:49374", "pw");
        write_registration(&path, &reg).unwrap();
        assert_eq!(read_registration(&path).unwrap(), reg);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let other = Registration::new("1.0.0", "http://127.0.0.1:49374", "pw");
        remove_registration_if_owned(&path, &other);
        assert!(path.exists());
        remove_registration_if_owned(&path, &reg);
        assert!(!path.exists());
    }
}
