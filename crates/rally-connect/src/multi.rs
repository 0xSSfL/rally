//! Multi-account relay helpers.
//!
//! A machine can belong to several relay groups (one per GitHub account, or a
//! shared key like `personal`). These helpers fan requests out over every group
//! and merge the results, so a login screen shows the buildbox server and the
//! home machine in one list even when they use different `gh` accounts.

use std::collections::HashMap;

use crate::client;
use crate::config::ConnectConfig;
use crate::protocol::{Device, Frame};

/// Devices grouped by the account key that can address them.
pub async fn devices_by_account(config: &ConnectConfig) -> Vec<(String, Vec<Device>)> {
    let mut out = Vec::new();
    for account in config.accounts() {
        // One group being unreachable must not hide the others.
        if let Ok(devices) = client::devices(&config.relay, &account.token).await {
            out.push((account.account.clone(), devices));
        }
    }
    out
}

/// Every device visible through any of this machine's account groups,
/// deduplicated by device id (a device can be registered in two groups).
pub async fn all_devices(config: &ConnectConfig) -> anyhow::Result<Vec<Device>> {
    let mut by_id: HashMap<String, Device> = HashMap::new();
    for (_, devices) in devices_by_account(config).await {
        for device in devices {
            // Prefer the most recently seen copy of a device id.
            match by_id.get_mut(&device.id) {
                Some(existing) if existing.last_seen >= device.last_seen => {}
                _ => {
                    by_id.insert(device.id.clone(), device);
                }
            }
        }
    }
    let mut out: Vec<Device> = by_id.into_values().collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    // Piggyback on the fetch that already happened: the fleet rail and `machine.list` share this
    // snapshot instead of each asking the relay again.
    crate::fleet::record(&out);
    Ok(out)
}

/// Poll every group for frames addressed to this machine, keeping each group's
/// own token (frames are scoped to the group that owns the device).
pub async fn poll_all(config: &ConnectConfig) -> anyhow::Result<Vec<(String, Frame)>> {
    let mut out = Vec::new();
    for account in config.accounts() {
        if let Ok(frames) = client::poll_frames(&config.relay, &account.token, &account.device.id).await {
            for frame in frames {
                out.push((account.account.clone(), frame));
            }
        }
    }
    Ok(out)
}

/// Heartbeat every group: one relay poll per account refreshes all of our
/// devices' `last_seen`, no matter which GitHub account each one used.
pub async fn heartbeat_all(config: &ConnectConfig) {
    for account in config.accounts() {
        let _ = client::poll_frames(&config.relay, &account.token, &account.device.id).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: &str, seen: u64) -> Device {
        Device { id: id.into(), name: name.into(), public_key: "k".into(), harnesses: vec![], last_seen: seen }
    }

    #[test]
    fn dedupe_prefers_the_most_recently_seen_copy() {
        // Mirrors `all_devices`' merge rule without a live relay.
        let mut by_id: HashMap<String, Device> = HashMap::new();
        for d in [device("a", "buildbox", 10), device("a", "buildbox", 20), device("b", "laptop", 5)] {
            match by_id.get_mut(&d.id) {
                Some(existing) if existing.last_seen >= d.last_seen => {}
                _ => {
                    by_id.insert(d.id.clone(), d);
                }
            }
        }
        assert_eq!(by_id.len(), 2);
        assert_eq!(by_id["a"].last_seen, 20);
    }
}
