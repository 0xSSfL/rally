//! Login environments from Connect relay devices (the source of truth).
//!
//! Instead of probing SSH hosts, ask the relay for the devices registered
//! under the same GitHub account. A device is online if it polled recently —
//! `rally serve` refreshes `last_seen` on every poll.

use std::time::Duration;

use crate::config::ConnectConfig;
use crate::protocol::{Device, ONLINE_WINDOW_MS, now_ms};

/// One selectable environment on the login screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    pub id: String,
    pub name: String,
    pub online: bool,
    /// Agent CLIs the device reported at `connect setup`.
    pub harnesses: Vec<String>,
    /// Milliseconds since the relay last saw the device (`None` if never).
    pub seen_ago_ms: Option<u64>,
}

impl Environment {
    /// `Local` is always selectable and has no relay presence.
    pub fn local(harnesses: Vec<String>) -> Self {
        Self { id: "local".into(), name: "Local".into(), online: true, harnesses, seen_ago_ms: Some(0) }
    }

    pub fn from_device(device: Device, now: u64) -> Self {
        let seen_ago_ms = (device.last_seen > 0).then(|| now.saturating_sub(device.last_seen));
        let online = seen_ago_ms.is_some_and(|ago| ago < ONLINE_WINDOW_MS);
        Self {
            id: device.id,
            name: device.name,
            online,
            harnesses: device.harnesses,
            seen_ago_ms,
        }
    }

    /// `laptop · 2 agents`, or `laptop · offline`.
    pub fn summary(&self) -> String {
        let agents = match self.harnesses.len() {
            0 => String::new(),
            1 => " · 1 agent".to_string(),
            n => format!(" · {n} agents"),
        };
        if !self.online {
            return format!("{}{}", self.name, if agents.is_empty() { " · offline".into() } else { format!("{agents} · offline") });
        }
        format!("{}{agents}", self.name)
    }
}

/// Relay devices for the signed-in account, online first then by name.
///
/// Returns an empty list when Connect is not configured or the relay is
/// unreachable — callers then fall back to SSH machines.
pub async fn connect_environments(dir: &std::path::Path) -> Vec<Environment> {
    let Ok(Some(config)) = ConnectConfig::load_from(dir) else {
        return Vec::new();
    };
    // All account groups: the buildbox server (example-account) and this machine
    // (0xSSfL) appear together when both keys are registered.
    let Ok(devices) = crate::multi::all_devices(&config).await else {
        return Vec::new();
    };
    let now = now_ms();
    sort_environments(devices.into_iter().map(|d| Environment::from_device(d, now)).collect())
}

/// Online first, then by name; ties keep a stable order for the picker.
pub fn sort_environments(mut list: Vec<Environment>) -> Vec<Environment> {
    list.sort_by(|a, b| b.online.cmp(&a.online).then_with(|| a.name.cmp(&b.name)).then_with(|| a.id.cmp(&b.id)));
    list
}

/// Poll interval for the relay (`rally serve` presence heartbeat).
pub const POLL_INTERVAL: Duration = Duration::from_millis(300);

/// How often the login screen refreshes presence.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(5);

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, last_seen: u64, harnesses: &[&str]) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            public_key: "pk".into(),
            harnesses: harnesses.iter().map(|h| h.to_string()).collect(),
            last_seen,
        }
    }

    #[test]
    fn recently_seen_device_is_online() {
        let now = 1_000_000;
        let env = Environment::from_device(device("d", "laptop", now - 1_000, &["opencode"]), now);
        assert!(env.online);
        assert_eq!(env.seen_ago_ms, Some(1_000));
        assert_eq!(env.summary(), "laptop · 1 agent");
    }

    #[test]
    fn stale_device_is_offline_but_still_listed() {
        let now = 1_000_000;
        let env = Environment::from_device(device("d", "server", now - ONLINE_WINDOW_MS - 1, &[]), now);
        assert!(!env.online);
        assert_eq!(env.summary(), "server · offline");
    }

    #[test]
    fn never_seen_device_is_offline_without_age() {
        let env = Environment::from_device(device("d", "box", 0, &["a", "b"]), 500);
        assert!(!env.online);
        assert_eq!(env.seen_ago_ms, None);
        assert_eq!(env.summary(), "box · 2 agents · offline");
    }

    #[test]
    fn sorting_puts_online_first_then_name() {
        let now = 60_000;
        let list = sort_environments(vec![
            Environment::from_device(device("1", "zeta", now - 60_000, &[]), now),
            Environment::from_device(device("2", "beta", now - 10, &[]), now),
            Environment::from_device(device("3", "alpha", now - 20, &[]), now),
        ]);
        let names: Vec<&str> = list.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "beta", "zeta"]);
        assert!(list[0].online && list[1].online);
        assert!(!list[2].online);
    }

    #[test]
    fn local_is_always_available() {
        let env = Environment::local(vec!["opencode".into()]);
        assert!(env.online);
        assert_eq!(env.summary(), "Local · 1 agent");
    }
}
