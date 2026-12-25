//! The last device-list snapshot, shared by the fleet rail and the `machine.list` builtin.
//!
//! This module never opens a socket of its own. Its only source is the existing
//! [`crate::multi::all_devices`] relay fetch, which records its result here every time it runs
//! (the TUI's fleet rail, the presence heartbeat and the `connect devices` command already call
//! it). A tool asking for the snapshot reuses a fresh cache, or runs that same fetch once when the
//! cache has gone stale — no new transport, no new request type, no key material kept by callers.

use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::config::ConnectConfig;
use crate::protocol::Device;

/// How long a cached device list is served before the existing fleet fetch may run again. The
/// TUI polls the rail every 5 s; a tool call does not need to be more current than that.
pub const REFRESH: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Cache {
    devices: Vec<Device>,
    fetched: Option<Instant>,
}

impl Cache {
    fn record(&mut self, devices: &[Device]) {
        self.devices = devices.to_vec();
        self.fetched = Some(Instant::now());
    }

    /// A copy, so a caller can sort or project it without touching the cached state.
    fn cached(&self) -> Vec<Device> {
        self.devices.clone()
    }

    fn fresh(&self) -> bool {
        self.fetched.is_some_and(|at| at.elapsed() < REFRESH)
    }
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

fn cache() -> &'static Mutex<Cache> {
    CACHE.get_or_init(|| Mutex::new(Cache::default()))
}

/// Keep a device list another caller already fetched. No I/O and no config change.
pub fn record(devices: &[Device]) {
    cache().lock().unwrap_or_else(|e| e.into_inner()).record(devices);
}

/// The last fetched device list, or an empty list before the first fetch.
pub fn cached() -> Vec<Device> {
    cache().lock().unwrap_or_else(|e| e.into_inner()).cached()
}

fn fresh() -> bool {
    cache().lock().unwrap_or_else(|e| e.into_inner()).fresh()
}

/// The snapshot for a read-only consumer: a fresh cached list, otherwise one call to the same
/// fleet fetch the TUI uses. A relay or config failure keeps the last known list (possibly empty)
/// instead of surfacing transport errors to a model.
pub async fn snapshot(config_dir: &Path) -> Vec<Device> {
    if fresh() {
        return cached();
    }
    let Some(config) = ConnectConfig::load_from(config_dir).ok().flatten() else {
        return cached();
    };
    match crate::multi::all_devices(&config).await {
        // `all_devices` records the list it returned, so no second write is needed here.
        Ok(devices) => devices,
        Err(_) => cached(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str) -> Device {
        Device { id: id.into(), name: id.into(), public_key: "secret-key".into(), harnesses: vec![], last_seen: 0 }
    }

    #[test]
    fn record_keeps_a_copy_in_the_order_it_was_given() {
        // A local cache keeps this test independent of other relay tests that also fetch devices.
        let mut cache = Cache::default();
        cache.record(&[device("b"), device("a")]);
        let mut borrowed = cache.cached();
        borrowed.clear();
        assert_eq!(cache.cached().iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), vec!["b", "a"]);
        assert!(cache.fresh());
    }
}
