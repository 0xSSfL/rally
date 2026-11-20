//! Environment checker for Connect devices (the new source of truth).
//!
//! Instead of probing SSH hosts, we ask the relay for devices registered under
//! the same GitHub account. A device is "online" if it has been seen recently
//! (it polls the relay while `rally serve` is running).

use crate::environment::MachineStatus;
use std::time::{SystemTime, UNIX_EPOCH};

const ONLINE_WINDOW_MS: u64 = 15_000;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

/// Check which Connect devices are online (and their installed harnesses).
pub fn check_connect_environments() -> Vec<MachineStatus> {
    use crate::connect::client;
    use crate::connect::config::ConnectConfig;

    let Some(config) = ConnectConfig::load().ok().flatten() else {
        return Vec::new();
    };
    let Ok(devices) = client::devices(&config.relay, &config.token) else {
        return Vec::new();
    };
    let now = now_ms();
    let mut out: Vec<MachineStatus> = devices
        .into_iter()
        .map(|d| {
            let online = d.last_seen > 0 && now.saturating_sub(d.last_seen) < ONLINE_WINDOW_MS;
            MachineStatus {
                machine_id: d.id,
                name: d.name,
                available: online,
                providers: d.harnesses,
            }
        })
        .collect();
    out.sort_by(|a, b| b.available.cmp(&a.available).then(a.name.cmp(&b.name)));
    out
}
