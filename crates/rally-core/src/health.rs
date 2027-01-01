//! Persistent per-account/per-model provider health (`~/.local/state/rally/health.json`).
//!
//! Every turn a request is sent through a provider account; when that account is rate-limited, out of
//! quota, or unreachable, the next turn should not have to discover it again. This registry is that
//! memory: [`State::from_kind`] turns a `SessionError.kind` into a [`State`], [`Health::record_failure`]
//! remembers it with a cooldown, and [`Health::available`] lets the router skip a dead account until the
//! cooldown expires instead of re-hitting it.
//!
//! Times are epoch milliseconds as `f64`, the same unit as `ProviderQuota.resets_at` in
//! [`crate::provider_usage`]. There is no wall-clock type: callers pass `now_ms` (see [`now_ms`]) so the
//! behaviour is testable.
//!
//! # File format
//!
//! ```json
//! {"version": 1, "records": [{"provider": "...", "account": "...", "model": "...", "state": "ok", ...}]}
//! ```
//!
//! Records are sorted by (provider, account, model) so the file diffs stably. Unknown fields are
//! tolerated on read; a wrong `version` or an unparsable body loads as an empty registry — this file is
//! a cache of observations, never a source of truth, so a damaged one must never break a session.
//!
//! # Concurrency
//!
//! [`Health::save`] is a plain atomic write (temp file + rename) and is **not** locked: it is for the
//! process that owns the data in memory. [`Health::update`] is the concurrency-safe entry point and is
//! what callers use: it takes the exclusive `health` file lock, re-reads the file, applies the closure,
//! prunes and saves. Two processes updating different keys therefore both survive.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rally_util::Global;
use serde::{Deserialize, Serialize};

/// The registry's filename inside the state directory.
pub const FILE: &str = "health.json";

/// On-disk schema version. A different version loads as an empty registry.
const VERSION: u32 = 1;

/// An `Ok` record older than this carries no useful information any more.
const OK_TTL_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// A failed record whose cooldown expired longer ago than this is dropped, so a recovered provider is
/// not remembered as broken forever.
const EXPIRED_GRACE_MS: f64 = 60.0 * 60.0 * 1000.0;

/// The availability of one account's access to one model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ok,
    RateLimited,
    QuotaExhausted,
    AuthFailed,
    Overloaded,
    Unreachable,
}

impl State {
    /// Map a `SessionError.kind` string to a health state. `None` for kinds that are not
    /// provider-availability signals (content filters, invalid requests, tool bugs…).
    pub fn from_kind(kind: &str) -> Option<State> {
        match kind {
            "provider.rate-limit" => Some(State::RateLimited),
            "provider.quota"
            | "provider.free-limit"
            | "provider.go-limit"
            | "provider.budget-limit"
            | "provider.model-budget-limit"
            | "provider.chatgpt-limit" => Some(State::QuotaExhausted),
            "provider.auth" => Some(State::AuthFailed),
            "provider.internal" => Some(State::Overloaded),
            "provider.transport" | "provider.no-route" | "provider.timeout" => Some(State::Unreachable),
            // Not availability: the request or its output was wrong, not the account.
            "provider.content-filter"
            | "provider.invalid-request"
            | "provider.invalid-output"
            | "provider.unsupported-operation"
            | "provider.unknown" => None,
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::RateLimited => "rate_limited",
            State::QuotaExhausted => "quota_exhausted",
            State::AuthFailed => "auth_failed",
            State::Overloaded => "overloaded",
            State::Unreachable => "unreachable",
        }
    }
}

/// Identity of one account's access to one model.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub provider: String,
    pub account: Option<String>,
    pub model: String,
}

impl Key {
    pub fn new(provider: impl Into<String>, account: Option<String>, model: impl Into<String>) -> Key {
        Key { provider: provider.into(), account, model: model.into() }
    }

    /// `provider/account / model`, or `provider / model` when no account is known.
    pub fn display(&self) -> String {
        match self.account.as_deref().filter(|a| !a.is_empty()) {
            Some(account) => format!("{}/{account} / {}", self.provider, self.model),
            None => format!("{} / {}", self.provider, self.model),
        }
    }
}

/// One stored observation. `provider`, `account` and `model` are repeated here so a record read from
/// the file stands on its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub model: String,
    pub state: State,
    /// Epoch ms after which this entry may be tried again; 0 = no cooldown.
    #[serde(default)]
    pub retry_at: f64,
    #[serde(default)]
    pub last_ok: f64,
    #[serde(default)]
    pub last_error: f64,
    #[serde(default)]
    pub failures: u32,
    /// The `SessionError.kind` that produced the last failure.
    #[serde(default)]
    pub kind: String,
}

impl Record {
    fn new(key: &Key, state: State) -> Record {
        Record {
            provider: key.provider.clone(),
            account: key.account.clone(),
            model: key.model.clone(),
            state,
            retry_at: 0.0,
            last_ok: 0.0,
            last_error: 0.0,
            failures: 0,
            kind: String::new(),
        }
    }
}

/// One structured failover switch, persisted so the desktop/TUI can show the last switch and the
/// transcript line can be rebuilt. Sanitized by construction: provider/model/account labels, the
/// router reason and the error *kind* only — never a raw provider error, URL or credential.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FailoverEvent {
    /// Epoch ms of the switch.
    pub at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub from_provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_account: Option<String>,
    pub from_model: String,
    pub to_provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_account: Option<String>,
    pub to_model: String,
    /// Router reason: `rate_limit`, `auth`, `overloaded`, `unreachable`, `timeout`, `quota`.
    pub reason: String,
    /// The `SessionError.kind` that triggered the switch.
    #[serde(default)]
    pub error_kind: String,
    /// Epoch ms when the failed entry may be retried; 0 = unknown/no cooldown.
    #[serde(default)]
    pub retry_at: f64,
}

/// The on-disk envelope. Kept separate from [`Health`] so the map stays the in-memory index.
#[derive(Debug, Serialize, Deserialize)]
struct FileBody {
    version: u32,
    #[serde(default)]
    records: Vec<Record>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_failover: Option<FailoverEvent>,
}

/// The in-memory registry: one [`Record`] per [`Key`], ordered by that key.
#[derive(Debug, Clone, Default)]
pub struct Health {
    records: BTreeMap<Key, Record>,
    last_failover: Option<FailoverEvent>,
}

impl Health {
    /// `global.state.join(FILE)`.
    pub fn path(global: &Global) -> PathBuf {
        global.state.join(FILE)
    }

    /// Never fails: a missing, unreadable or corrupt file is an empty registry.
    pub fn load(global: &Global) -> Health {
        let Ok(text) = std::fs::read_to_string(Self::path(global)) else { return Health::default() };
        let Some(body) = serde_json::from_str::<FileBody>(&text).ok() else { return Health::default() };
        if body.version != VERSION {
            return Health::default();
        }
        let mut records = BTreeMap::new();
        for record in body.records {
            let key = Key::new(record.provider.clone(), record.account.clone(), record.model.clone());
            records.insert(key, record);
        }
        Health { records, last_failover: body.last_failover }
    }

    pub fn get(&self, key: &Key) -> Option<&Record> {
        self.records.get(key)
    }

    pub fn records(&self) -> impl Iterator<Item = &Record> {
        self.records.values()
    }

    /// True when there is no record, or its cooldown has expired.
    pub fn available(&self, key: &Key, now_ms: f64) -> bool {
        self.get(key).is_none_or(|record| now_ms >= record.retry_at)
    }

    /// Milliseconds until `key` may be retried; `None` when available now or unknown.
    pub fn remaining_ms(&self, key: &Key, now_ms: f64) -> Option<f64> {
        let record = self.get(key)?;
        (record.retry_at > now_ms).then_some(record.retry_at - now_ms)
    }

    /// Earliest instant any entry becomes available; for the TUI/status line.
    pub fn next_change_ms(&self, now_ms: f64) -> Option<f64> {
        self.records.values().map(|r| r.retry_at).filter(|retry_at| *retry_at > now_ms).reduce(f64::min)
    }

    pub fn record_failure(&mut self, key: Key, state: State, kind: &str, retry_at: f64, now_ms: f64) {
        let record = self.records.entry(key.clone()).or_insert_with(|| Record::new(&key, state));
        record.state = state;
        record.kind = kind.to_string();
        record.last_error = now_ms;
        record.retry_at = retry_at;
        record.failures = record.failures.saturating_add(1);
    }

    pub fn record_success(&mut self, key: Key, now_ms: f64) {
        let record = self.records.entry(key.clone()).or_insert_with(|| Record::new(&key, State::Ok));
        record.state = State::Ok;
        record.retry_at = 0.0;
        record.failures = 0;
        record.last_ok = now_ms;
        record.kind.clear();
    }

    /// The most recent structured failover switch, if any was recorded.
    pub fn last_failover(&self) -> Option<&FailoverEvent> {
        self.last_failover.as_ref()
    }

    pub fn record_failover(&mut self, event: FailoverEvent) {
        self.last_failover = Some(event);
    }

    /// Clear one entry's cooldown (owner action: Retry now / Clear cooldown). The record is
    /// removed entirely so the next request is tried immediately and re-observed from scratch.
    /// Returns whether a record existed.
    pub fn clear(&mut self, key: &Key) -> bool {
        self.records.remove(key).is_some()
    }

    /// Drop entries that carry no information: `Ok` older than 24 h, and failed entries whose
    /// cooldown expired more than 1 h ago (so a recovered provider is not remembered forever). A
    /// failure recorded without a cooldown is measured from its `last_error`.
    pub fn prune(&mut self, now_ms: f64) {
        self.records.retain(|_, record| match record.state {
            State::Ok => now_ms - record.last_ok <= OK_TTL_MS,
            _ => {
                let expired_at = if record.retry_at > 0.0 { record.retry_at } else { record.last_error };
                now_ms - expired_at <= EXPIRED_GRACE_MS
            }
        });
    }

    /// Atomic, unlocked write of the whole registry. Use [`Health::update`] when another process may
    /// be writing too.
    pub fn save(&self, global: &Global) -> io::Result<()> {
        let body = FileBody {
            version: VERSION,
            records: self.records.values().cloned().collect(),
            last_failover: self.last_failover.clone(),
        };
        let text = serde_json::to_string_pretty(&body).map_err(io::Error::other)?;
        persist(&Self::path(global), &format!("{text}\n"))
    }

    /// Load → mutate → merge with what is on disk → prune → atomic save, under an exclusive file
    /// lock. Safe to call from several processes at once.
    ///
    /// The closure runs against the records read **under the lock**, so a concurrent process's newer
    /// knowledge is kept instead of being overwritten. Synchronous, and safe to call from inside a
    /// tokio runtime (the lock's heartbeat owns its own thread and runtime).
    pub fn update(global: &Global, now_ms: f64, f: impl FnOnce(&mut Health)) -> io::Result<()> {
        let _lock = Lock::acquire(&global.locks())?;
        let mut health = Health::load(global);
        f(&mut health);
        health.prune(now_ms);
        health.save(global)
    }
}

/// Epoch milliseconds as `f64`.
pub fn now_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as f64)
        .unwrap_or(0.0)
}

/// Write `file` atomically: a `<file>.<pid>.<uuid>.tmp` sibling with mode 0600, `sync_all`, then
/// rename over `file`. The temp file is removed on every failure path.
fn persist(file: &Path, text: &str) -> io::Result<()> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = PathBuf::from(format!("{}.{}.{}.tmp", file.display(), std::process::id(), uuid::Uuid::new_v4()));
    let result = (|| -> io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut handle = options.open(&temp)?;
        handle.write_all(text.as_bytes())?;
        handle.sync_all()?;
        std::fs::rename(&temp, file)
    })();
    let _ = std::fs::remove_file(&temp);
    result
}

/// The exclusive `health` lock, held for the critical section.
///
/// `rally_util::flock::acquire` is async and starts a heartbeat task on its runtime, and a task only
/// ticks while its runtime is being driven. So the acquire happens on a dedicated thread that keeps a
/// current-thread runtime busy for as long as the lock is held: the heartbeat keeps the lock fresh,
/// and [`Health::update`] itself stays synchronous and callable from anywhere (including inside a
/// tokio runtime).
struct Lock {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Lock {
    fn acquire(root: &Path) -> io::Result<Lock> {
        let root = root.to_path_buf();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::Builder::new().name("rally-health-lock".into()).spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.to_string()));
                    return;
                }
            };
            runtime.block_on(async move {
                let lease = match rally_util::flock::acquire(&root, "health", Default::default()).await {
                    Ok(lease) => lease,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };
                // The caller gone means nobody will read the result; drop the lease and stop.
                if ready_tx.send(Ok(())).is_err() {
                    return;
                }
                // Parking on the runtime (not on a channel outside it) is what lets the heartbeat tick.
                let _ = stop_rx.await;
                drop(lease);
            });
        })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Lock { stop: Some(stop_tx), thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(io::Error::other(e))
            }
            Err(_) => {
                let _ = thread.join();
                Err(io::Error::other("health lock thread stopped before taking the lock"))
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Dropping the sender ends the parked future, which drops the lease and releases the lock.
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use tempfile::TempDir;

    fn global(root: &Path) -> Global {
        let dir = |p: &str| {
            let d = root.join(p);
            std::fs::create_dir_all(&d).unwrap();
            d
        };
        Global {
            home: dir("home"),
            data: dir("data"),
            cache: dir("cache"),
            config: dir("config"),
            state: dir("state"),
            tmp: dir("tmp"),
            bin: dir("bin"),
            log: dir("log"),
            repos: dir("repos"),
        }
    }

    fn fixture() -> (TempDir, Global) {
        let tmp = tempfile::tempdir().unwrap();
        let global = global(tmp.path());
        (tmp, global)
    }

    fn key(provider: &str, account: Option<&str>, model: &str) -> Key {
        Key::new(provider, account.map(String::from), model)
    }

    const NOW: f64 = 1_700_000_000_000.0;

    #[test]
    fn missing_file_loads_as_empty() {
        let (_tmp, global) = fixture();
        let health = Health::load(&global);
        assert_eq!(health.records().count(), 0);
        let k = key("opencode", None, "gpt-5");
        assert!(health.get(&k).is_none());
        assert!(health.available(&k, NOW));
        assert_eq!(health.remaining_ms(&k, NOW), None);
        assert_eq!(health.next_change_ms(NOW), None);
    }

    #[test]
    fn corrupt_file_loads_as_empty_and_never_panics() {
        let (_tmp, global) = fixture();
        let path = Health::path(&global);

        std::fs::write(&path, "{ this is not json").unwrap();
        assert_eq!(Health::load(&global).records().count(), 0);

        std::fs::write(&path, "").unwrap();
        assert_eq!(Health::load(&global).records().count(), 0);

        // A wrong version is not ours to interpret.
        std::fs::write(
            &path,
            r#"{"version": 99, "records": [{"provider": "p", "model": "m", "state": "ok"}]}"#,
        )
        .unwrap();
        assert_eq!(Health::load(&global).records().count(), 0);

        // Unknown fields are tolerated and do not discard the record.
        std::fs::write(
            &path,
            concat!(
                r#"{"version": 1, "future": true, "records": ["#,
                r#"{"provider": "p", "model": "m", "state": "ok", "extra": 1}]}"#
            ),
        )
        .unwrap();
        let health = Health::load(&global);
        assert_eq!(health.records().count(), 1);
        assert_eq!(health.get(&key("p", None, "m")).unwrap().state, State::Ok);
    }

    #[test]
    fn failure_then_success_round_trips_through_the_file() {
        let (_tmp, global) = fixture();
        let k = key("opencode", Some("work"), "gpt-5");

        let mut health = Health::load(&global);
        health.record_failure(k.clone(), State::RateLimited, "provider.rate-limit", NOW + 30_000.0, NOW);
        health.record_failure(k.clone(), State::RateLimited, "provider.rate-limit", NOW + 60_000.0, NOW + 1_000.0);
        health.save(&global).unwrap();

        let loaded = Health::load(&global);
        let record = loaded.get(&k).expect("record survives the file");
        assert_eq!(record.state, State::RateLimited);
        assert_eq!(record.kind, "provider.rate-limit");
        assert_eq!(record.failures, 2);
        assert_eq!(record.retry_at, NOW + 60_000.0);
        assert_eq!(record.last_error, NOW + 1_000.0);
        assert_eq!(record.account.as_deref(), Some("work"));
        assert_eq!(record.provider, "opencode");
        assert_eq!(record.model, "gpt-5");

        let mut health = Health::load(&global);
        health.record_success(k.clone(), NOW + 90_000.0);
        health.save(&global).unwrap();

        let record = Health::load(&global).get(&k).cloned().expect("record survives success");
        assert_eq!(record.state, State::Ok);
        assert_eq!(record.retry_at, 0.0);
        assert_eq!(record.failures, 0);
        assert_eq!(record.last_ok, NOW + 90_000.0);
        assert_eq!(record.kind, "");
    }

    #[test]
    fn cooldown_expires_and_the_entry_becomes_available_again() {
        let k = key("opencode", None, "big-pickle");
        let mut health = Health::default();
        health.record_failure(k.clone(), State::Overloaded, "provider.internal", NOW + 5_000.0, NOW);

        assert!(!health.available(&k, NOW));
        assert_eq!(health.remaining_ms(&k, NOW), Some(5_000.0));
        assert_eq!(health.remaining_ms(&k, NOW + 2_500.0), Some(2_500.0));
        assert_eq!(health.next_change_ms(NOW), Some(NOW + 5_000.0));

        assert!(health.available(&k, NOW + 5_000.0));
        assert_eq!(health.remaining_ms(&k, NOW + 5_000.0), None);
        assert_eq!(health.next_change_ms(NOW + 5_000.0), None);
        // A record whose cooldown is only partly served still reports the next change.
        assert_eq!(health.next_change_ms(NOW - 1_000.0), Some(NOW + 5_000.0));
    }

    #[test]
    fn prune_drops_stale_ok_and_long_expired_failures() {
        let mut health = Health::default();
        const HOUR: f64 = 60.0 * 60.0 * 1000.0;

        let stale_ok = key("p", None, "stale-ok");
        let fresh_ok = key("p", None, "fresh-ok");
        let long_expired = key("p", None, "long-expired");
        let just_expired = key("p", None, "just-expired");
        let cooling = key("p", None, "cooling");

        health.record_success(stale_ok.clone(), NOW - 25.0 * HOUR);
        health.record_success(fresh_ok.clone(), NOW - 1.0 * HOUR);
        health.record_failure(
            long_expired.clone(),
            State::RateLimited,
            "provider.rate-limit",
            NOW - 2.0 * HOUR,
            NOW - 3.0 * HOUR,
        );
        health.record_failure(
            just_expired.clone(),
            State::RateLimited,
            "provider.rate-limit",
            NOW - 30.0 * 60_000.0,
            NOW - HOUR,
        );
        health.record_failure(cooling.clone(), State::RateLimited, "provider.rate-limit", NOW + HOUR, NOW);

        health.prune(NOW);

        assert!(health.get(&stale_ok).is_none(), "an Ok record older than 24 h is dropped");
        assert!(health.get(&fresh_ok).is_some());
        assert!(health.get(&long_expired).is_none(), "a failure expired more than 1 h ago is dropped");
        assert!(health.get(&just_expired).is_some(), "a failure expired under 1 h ago is kept");
        assert!(health.get(&cooling).is_some(), "a still-cooling entry is kept");
    }

    #[test]
    fn update_merges_with_what_another_process_wrote() {
        let (_tmp, global) = fixture();
        let first = key("opencode", None, "first");
        let second = key("opencode", None, "second");

        let mut seed = Health::default();
        seed.record_failure(first.clone(), State::RateLimited, "provider.rate-limit", NOW + 10_000.0, NOW);
        seed.save(&global).unwrap();

        Health::update(&global, NOW, |health| {
            health.record_success(second.clone(), NOW);
        })
        .unwrap();

        let merged = Health::load(&global);
        assert_eq!(merged.records().count(), 2);
        assert_eq!(merged.get(&first).unwrap().state, State::RateLimited);
        assert_eq!(merged.get(&second).unwrap().state, State::Ok);
    }

    #[test]
    fn records_are_written_in_stable_order() {
        let (_tmp, global) = fixture();
        let mut health = Health::default();
        // Insert deliberately out of order.
        health.record_success(key("p", None, "m"), NOW);
        health.record_failure(key("a", Some("b"), "y"), State::RateLimited, "provider.rate-limit", NOW, NOW);
        health.record_success(key("a", None, "z"), NOW);
        health.record_success(key("a", None, "b"), NOW);
        health.save(&global).unwrap();

        let text = std::fs::read_to_string(Health::path(&global)).unwrap();
        let body: serde_json::Value = serde_json::from_str(&text).unwrap();
        let order: Vec<String> = body["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let key = Key::new(
                    r["provider"].as_str().unwrap(),
                    r["account"].as_str().map(String::from),
                    r["model"].as_str().unwrap(),
                );
                key.display()
            })
            .collect();
        assert_eq!(order, vec!["a / b", "a / z", "a/b / y", "p / m"]);
    }

    #[test]
    fn state_from_kind_maps_the_provider_error_kinds() {
        let cases: &[(&str, Option<State>)] = &[
            ("provider.rate-limit", Some(State::RateLimited)),
            ("provider.quota", Some(State::QuotaExhausted)),
            ("provider.free-limit", Some(State::QuotaExhausted)),
            ("provider.go-limit", Some(State::QuotaExhausted)),
            ("provider.budget-limit", Some(State::QuotaExhausted)),
            ("provider.model-budget-limit", Some(State::QuotaExhausted)),
            ("provider.chatgpt-limit", Some(State::QuotaExhausted)),
            ("provider.auth", Some(State::AuthFailed)),
            ("provider.internal", Some(State::Overloaded)),
            ("provider.transport", Some(State::Unreachable)),
            ("provider.no-route", Some(State::Unreachable)),
            ("provider.timeout", Some(State::Unreachable)),
            ("provider.content-filter", None),
            ("provider.invalid-request", None),
            ("provider.invalid-output", None),
            ("provider.unsupported-operation", None),
            ("provider.unknown", None),
            ("", None),
            ("something.else", None),
        ];
        for (kind, expected) in cases {
            assert_eq!(State::from_kind(kind), *expected, "kind = {kind}");
        }
        // Every mapped state has a distinct stable string.
        let states = [
            State::Ok,
            State::RateLimited,
            State::QuotaExhausted,
            State::AuthFailed,
            State::Overloaded,
            State::Unreachable,
        ];
        let mut strings: Vec<&str> = states.iter().map(State::as_str).collect();
        strings.sort_unstable();
        strings.dedup();
        assert_eq!(strings.len(), states.len());
    }

    #[cfg(unix)]
    #[test]
    fn file_is_0600_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let (_tmp, global) = fixture();
        let mut health = Health::default();
        health.record_success(key("p", None, "m"), NOW);
        health.save(&global).unwrap();

        let mode = std::fs::metadata(Health::path(&global)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn concurrent_updates_do_not_lose_records() {
        let (_tmp, global) = fixture();
        std::thread::scope(|scope| {
            for i in 0..8 {
                let global = &global;
                scope.spawn(move || {
                    let key = Key::new("opencode", None, format!("model-{i}"));
                    Health::update(global, NOW, |health| {
                        health.record_failure(key, State::RateLimited, "provider.rate-limit", NOW + 1_000.0, NOW);
                    })
                    .unwrap();
                });
            }
        });

        let health = Health::load(&global);
        assert_eq!(health.records().count(), 8);
        for i in 0..8 {
            let key = Key::new("opencode", None, format!("model-{i}"));
            assert_eq!(health.get(&key).unwrap().state, State::RateLimited, "model-{i} survived");
        }
    }

    #[test]
    fn clear_and_last_failover_round_trip() {
        let (_tmp, global) = fixture();
        let k = key("opencode", None, "deepseek");
        let mut health = Health::default();
        health.record_failure(k.clone(), State::QuotaExhausted, "provider.free-limit", NOW + 60_000.0, NOW);
        health.record_failover(FailoverEvent {
            at: NOW,
            session_id: Some("ses_1".into()),
            from_provider: "opencode".into(),
            from_account: None,
            from_model: "deepseek".into(),
            to_provider: "nara".into(),
            to_account: Some("Account 1".into()),
            to_model: "glm".into(),
            reason: "rate_limit".into(),
            error_kind: "provider.free-limit".into(),
            retry_at: NOW + 60_000.0,
        });
        health.save(&global).unwrap();

        let mut loaded = Health::load(&global);
        assert_eq!(loaded.last_failover().map(|e| e.to_model.as_str()), Some("glm"));
        assert!(loaded.clear(&k), "clearing a cooling entry reports it existed");
        assert!(!loaded.clear(&k), "clearing twice is a no-op");
        assert!(loaded.available(&k, NOW));
        loaded.save(&global).unwrap();
        let reloaded = Health::load(&global);
        assert_eq!(reloaded.records().count(), 0);
        assert_eq!(reloaded.last_failover().map(|e| e.reason.as_str()), Some("rate_limit"));
    }

    #[test]
    fn update_works_inside_a_runtime() {
        let (_tmp, global) = fixture();
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let key = Key::new("opencode", None, "inside-runtime");

        runtime.block_on(async {
            let global = global.clone();
            let handle = tokio::task::spawn_blocking(move || {
                Health::update(&global, NOW, |health| {
                    health.record_success(key, NOW);
                })
            });
            handle.await.unwrap().unwrap();
        });

        let health = Health::load(&global);
        assert_eq!(health.get(&Key::new("opencode", None, "inside-runtime")).unwrap().state, State::Ok);
    }
}
