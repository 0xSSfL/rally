//! Per-credential scheduling: a slot pool that keeps each key inside its concurrency allowance, and
//! a quota-aware sticky chooser that spreads a chat across keys.
//!
//! Two independent mechanisms, designed to compose:
//!
//! * [`SlotPool`] — at most [`DEFAULT_SLOTS`] requests in flight **per credential** (per integration
//!   and label). A provider that allows five concurrent requests per key answers the sixth with a
//!   `429`; the pool turns that into a queue instead of an error. A permit is held for exactly the
//!   life of one HTTP request and released by its guard on success, error and cancellation alike, so
//!   a dropped future cannot permanently shrink a key.
//! * [`Schedule`] — the turn-start choice of *which* key serves. Sticky: the session's current key
//!   keeps the turn while it has quota headroom and a free slot (prompt caching and per-chat
//!   continuity). Otherwise the key with the most remaining quota that has a free slot.
//!
//! Quota comes from [`CredentialQuotaSource`], cached in [`QuotaCache`] with a TTL and refreshed in
//! the background — never on the request path. A failed read leaves the key's quota *unknown*, which
//! [`ScheduleEntry::exhausted`] treats as "not exhausted": the slot pool and the health registry then
//! decide, and the turn is never failed over a quota probe.
//!
//! Nothing here reads or writes another tool's storage: the credential rows come from rally's own
//! database, through the caller.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::Mutex;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use rally_ai::credentials::{Credential, CredentialValue};

use crate::health;
use crate::usage_limits::{Http, ReqwestHttp, Response};

/// Compatibility concurrency default. `router.account_limits` can override it by integration/key;
/// this is not an assumption about any provider's requests-per-minute allowance.
pub const DEFAULT_SLOTS: usize = 5;

/// Default lifetime of a quota reading, in milliseconds.
pub const DEFAULT_QUOTA_TTL_MS: f64 = 60_000.0;

/// A failed read is retried sooner than a good one, so a transient 503 does not leave a key's quota
/// unknown for a whole TTL.
pub const QUOTA_TTL_AFTER_FAILURE_MS: f64 = 15_000.0;

/// How many quota probes may run at once. Probes are free but not free of sockets; a process with
/// dozens of keys should not open dozens of connections at the start of a turn.
const PROBE_CONCURRENCY: usize = 4;

/// A key is "out of headroom" when less than this share of its allowance is left…
pub const LOW_WATER_RATIO: f64 = 0.02;
/// …or less than this many tokens, whichever is larger. Both are deliberately generous: a request can
/// cost tens of thousands of tokens, and starting one that cannot finish is worse than moving a turn.
pub const LOW_WATER_MIN: f64 = 1_000_000.0;

/// The `User-Agent` quota probes send: Rally identifies itself honestly. A provider edge that
/// blocks it yields an unknown quota reading, never an impersonated client.
pub fn quota_user_agent() -> String {
    format!("rally/{}", rally_util::version::VERSION)
}

/// Identity of one credential's slot pool: an integration and a label. Labels are unique per
/// integration, not globally, so both halves are needed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SlotKey {
    pub integration_id: String,
    pub label: String,
}

impl SlotKey {
    pub fn new(integration_id: impl Into<String>, label: impl Into<String>) -> SlotKey {
        SlotKey { integration_id: integration_id.into(), label: label.into() }
    }

    pub fn display(&self) -> String {
        format!("{}/{}", self.integration_id, self.label)
    }
}

/// One held slot. Dropping it returns the permit to the pool; there is no other way to release one,
/// which is what makes a leaked permit impossible.
pub struct SlotPermit {
    _permit: OwnedSemaphorePermit,
}

/// The per-credential concurrency limiter.
///
/// A semaphore is created lazily per [`SlotKey`] and kept for the life of the pool: a key's slot count
/// is a property of the provider's account, not of a turn, and re-creating it per turn would hand out
/// a fresh five every time.
pub struct SlotPool {
    limit: usize,
    slots: Mutex<HashMap<SlotKey, Arc<Semaphore>>>,
    limits: Mutex<HashMap<SlotKey, AccountLimits>>,
    starts: Mutex<HashMap<SlotKey, VecDeque<tokio::time::Instant>>>,
    cooldowns: Mutex<HashMap<SlotKey, tokio::time::Instant>>,
    ambiguous_limits: Mutex<HashMap<String, (String, tokio::time::Instant)>>,
}

/// Optional local limits, independent of token quota. Unspecified RPM is unlimited: providers do
/// not all have a five-requests/minute free tier. Limits apply within this rally process only.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct AccountLimits {
    pub concurrency: Option<std::num::NonZeroUsize>,
    pub rpm: Option<std::num::NonZeroUsize>,
}

impl SlotPool {
    pub fn new(limit: usize) -> Arc<SlotPool> {
        Arc::new(SlotPool {
            limit: limit.clamp(1, Semaphore::MAX_PERMITS), slots: Mutex::new(HashMap::new()),
            limits: Mutex::new(HashMap::new()), starts: Mutex::new(HashMap::new()),
            cooldowns: Mutex::new(HashMap::new()),
            ambiguous_limits: Mutex::new(HashMap::new()),
        })
    }

    /// Configure before the first request. Live changes replace an idle semaphore only; in-flight
    /// permits must never become detached from the semaphore enforcing their limit.
    pub fn configure(&self, key: &SlotKey, mut limits: AccountLimits) {
        let mut configured = self.limits.lock();
        let previous = configured.get(key).copied().unwrap_or_default();
        let old = previous.concurrency.map_or(self.limit, |v| v.get()).min(Semaphore::MAX_PERMITS);
        let new = limits.concurrency.map_or(self.limit, |v| v.get()).min(Semaphore::MAX_PERMITS);
        let mut slots = self.slots.lock();
        if old != new {
            match slots.get(key) {
                Some(s) if s.available_permits() != old || Arc::strong_count(s) != 1 => {
                    limits.concurrency = previous.concurrency;
                }
                Some(_) => { slots.remove(key); }
                None => {}
            }
        }
        configured.insert(key.clone(), limits);
    }

    fn key_limit(&self, key: &SlotKey) -> usize {
        self.limits.lock().get(key).and_then(|l| l.concurrency).map_or(self.limit, |v| v.get()).min(Semaphore::MAX_PERMITS)
    }

    /// Shared across models of the same integration. A provider-wide outage uses label `*`, while
    /// credential limits cool just the key that failed.
    pub fn cool_down(&self, key: SlotKey, delay: std::time::Duration) {
        if let Some(until) = tokio::time::Instant::now().checked_add(delay) {
            self.cooldowns.lock().entry(key).and_modify(|at| *at = (*at).max(until)).or_insert(until);
        }
    }

    /// Forget the recorded cooldown for exactly one credential: the owner's explicit
    /// Retry now / clear-cooldown for that key. The integration-wide `*` cooldown is a
    /// provider-wide signal, not this credential's, and is never removed here — clearing
    /// it would un-park every other session/key of the integration. A `*` key itself is
    /// likewise refused: there is no single credential to scope the clear to.
    /// Concurrency and RPM limits are local configuration, not cooldowns, and stay.
    pub fn clear_cooldown(&self, key: &SlotKey) {
        if key.label == "*" {
            return;
        }
        self.cooldowns.lock().remove(key);
    }

    /// Stop alternate-key attempts after two distinct keys hit an unknown limit inside its cooldown.
    /// That is evidence of shared capacity, not a reason to sweep the remaining credentials.
    /// Already in-flight requests cannot be recalled; explicit per-key limits bypass this heuristic.
    pub fn ambiguous_rate_limit(&self, integration: &str, label: &str, delay: std::time::Duration) -> bool {
        let now = tokio::time::Instant::now();
        let until = now.checked_add(delay.max(std::time::Duration::from_secs(1))).unwrap_or(now);
        let mut limits = self.ambiguous_limits.lock();
        let credential_scoped = !limits.get(integration).is_some_and(|(previous, until)| previous != label && *until > now);
        if credential_scoped {
            limits.insert(integration.to_string(), (label.to_string(), until));
        }
        credential_scoped
    }

    fn ready_at(&self, key: &SlotKey) -> tokio::time::Instant {
        let now = tokio::time::Instant::now();
        let cooldowns = self.cooldowns.lock();
        let mut ready = cooldowns.get(key).copied().unwrap_or(now)
            .max(cooldowns.get(&SlotKey::new(&key.integration_id, "*")).copied().unwrap_or(now));
        drop(cooldowns);
        if let Some(rpm) = self.limits.lock().get(key).and_then(|l| l.rpm) {
            let mut starts = self.starts.lock();
            let starts = starts.entry(key.clone()).or_default();
            while starts.front().is_some_and(|at| *at + std::time::Duration::from_secs(60) <= now) {
                starts.pop_front();
            }
            if starts.len() >= rpm.get() {
                if let Some(at) = starts.front() { ready = ready.max(*at + std::time::Duration::from_secs(60)); }
            }
        }
        ready
    }

    /// The default pool: [`DEFAULT_SLOTS`] per credential.
    ///
    /// A pool is owned by one [`crate::app::App`], and an `App` is one per process (the server, the
    /// TUI host, a one-shot CLI). That makes the limit process-wide in the sense that matters: every
    /// session and every request in the process draws from the same five permits. It is *not* a
    /// `static`, so two `App`s in one process (only tests do that) cannot starve each other.
    pub fn shared() -> Arc<SlotPool> {
        SlotPool::new(DEFAULT_SLOTS)
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    fn semaphore(&self, key: &SlotKey) -> Arc<Semaphore> {
        let limit = self.key_limit(key);
        let mut slots = self.slots.lock();
        slots.entry(key.clone()).or_insert_with(|| Arc::new(Semaphore::new(limit))).clone()
    }

    /// Whether a request could start on this credential right now, without waiting. Used by the
    /// chooser to prefer a key that is free; a `false` here is not a refusal, only a hint.
    pub fn has_free(&self, key: &SlotKey) -> bool {
        if self.ready_at(key) > tokio::time::Instant::now() { return false; }
        match self.slots.lock().get(key) {
            Some(semaphore) => semaphore.available_permits() > 0,
            None => true,
        }
    }

    /// `(limit, in_use, rpm)` for health display; `None` when this pool has never seen the key
    /// and no limits are configured for it (unknown, not zero).
    pub fn snapshot(&self, key: &SlotKey) -> Option<(usize, usize, Option<usize>)> {
        let configured = self.limits.lock().get(key).copied();
        let seen = self.slots.lock().contains_key(key);
        if !seen && configured.is_none() {
            return None;
        }
        Some((
            self.key_limit(key),
            self.in_flight(key),
            configured.and_then(|limits| limits.rpm).map(|rpm| rpm.get()),
        ))
    }

    /// Requests currently holding a permit for this credential.
    pub fn in_flight(&self, key: &SlotKey) -> usize {
        let limit = self.key_limit(key);
        match self.slots.lock().get(key) {
            Some(semaphore) => limit.saturating_sub(semaphore.available_permits()),
            None => 0,
        }
    }

    /// Take a slot, waiting when the credential is full. `None` means the wait was cancelled, never
    /// that the credential is unusable: a caller that cannot get a permit queues, it does not fail.
    ///
    /// Cancellation-safe in both directions: dropping this future before it resolves leaves the
    /// semaphore untouched (tokio's `acquire_owned` is documented cancel-safe), and the returned
    /// guard releases its permit on drop.
    pub async fn acquire(&self, key: &SlotKey, cancel: &CancellationToken) -> Option<SlotPermit> {
        self.acquire_resumable(key, cancel, None).await
    }

    /// [`SlotPool::acquire`] plus the owner's Retry-now signal: while parked on this
    /// credential's recorded cooldown, the signal clears that one cooldown and the
    /// request proceeds to the normal checks. It does not clear the integration-wide
    /// `*` cooldown, break the concurrency semaphore, or spend past a configured RPM
    /// limit — those re-check as usual and keep the request parked. Parked state is
    /// only claimed for this cooldown/RPM wait, never for the semaphore queue, so
    /// `resume_wait` stays honest about what a click can do.
    pub async fn acquire_resumable(
        &self,
        key: &SlotKey,
        cancel: &CancellationToken,
        resume: Option<Arc<crate::coordinator::RetrySignal>>,
    ) -> Option<SlotPermit> {
        loop {
            let ready = self.ready_at(key);
            if ready > tokio::time::Instant::now() {
                let notified = resume.as_ref().map(|signal| signal.notified());
                match notified {
                    Some(notified) => {
                        tokio::pin!(notified);
                        // Register before claiming parked, so a Retry now that sees
                        // this wait parked always reaches the waiter.
                        notified.as_mut().enable();
                        let _parked = resume.as_ref().map(|signal| signal.park());
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return None,
                            _ = notified => self.clear_cooldown(key),
                            _ = tokio::time::sleep_until(ready) => {}
                        }
                    }
                    None => {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return None,
                            _ = tokio::time::sleep_until(ready) => {}
                        }
                    }
                }
            }
            let semaphore = self.semaphore(key);
            let permit = tokio::select! {
                biased;
                _ = cancel.cancelled() => return None,
                permit = semaphore.acquire_owned() => permit.ok()?,
            };
            // Re-check after acquiring: another request may have spent the last RPM token or
            // recorded a cooldown while this one was queued on concurrency.
            if self.ready_at(key) > tokio::time::Instant::now() {
                drop(permit);
                continue;
            }
            if let Some(rpm) = self.limits.lock().get(key).and_then(|l| l.rpm) {
                let mut starts = self.starts.lock();
                let starts = starts.entry(key.clone()).or_default();
                let now = tokio::time::Instant::now();
                while starts.front().is_some_and(|at| *at + std::time::Duration::from_secs(60) <= now) { starts.pop_front(); }
                if starts.len() >= rpm.get() { drop(permit); continue; }
                starts.push_back(now);
            }
            return Some(SlotPermit { _permit: permit });
        }
    }

    /// Acquire without a cancellation token, for callers that have none (tests, embedders).
    pub async fn acquire_blocking(&self, key: &SlotKey) -> SlotPermit {
        self.acquire(key, &CancellationToken::new()).await.expect("the slot semaphore is never closed")
    }
}

/// One slot to hold for the duration of a provider request: the pool it belongs to and the
/// credential it is charged to. Carried by [`crate::step::Input`].
#[derive(Clone)]
pub struct SlotRequest {
    pool: Arc<SlotPool>,
    key: SlotKey,
}

impl SlotRequest {
    pub fn new(pool: Arc<SlotPool>, key: SlotKey) -> SlotRequest {
        SlotRequest { pool, key }
    }

    pub fn key(&self) -> &SlotKey {
        &self.key
    }

    /// Wait for the credential's slot, or `None` when `cancel` fired first.
    pub async fn acquire(&self, cancel: CancellationToken) -> Option<SlotPermit> {
        self.pool.acquire(&self.key, &cancel).await
    }

    /// [`SlotRequest::acquire`] with the owner's Retry-now signal (see
    /// [`SlotPool::acquire_resumable`]).
    pub async fn acquire_resumable(
        &self,
        cancel: CancellationToken,
        resume: Option<Arc<crate::coordinator::RetrySignal>>,
    ) -> Option<SlotPermit> {
        self.pool.acquire_resumable(&self.key, &cancel, resume).await
    }
}

/// What a credential reports about its own allowance.
#[derive(Debug, Clone, PartialEq)]
pub struct CredentialQuota {
    /// `x-quota-remaining`.
    pub remaining: f64,
    /// `x-quota-limit`.
    pub limit: Option<f64>,
    /// `x-quota-reset`, epoch ms.
    pub resets_at: Option<f64>,
    /// Where the reading came from (`models-endpoint` for [`ModelsEndpointQuota`]).
    pub source: String,
}

impl CredentialQuota {
    /// Tokens below which the key is considered spent. Relative to the allowance when it is known, so
    /// a small daily budget is not held to the same absolute floor as a large one.
    pub fn low_water(&self) -> f64 {
        match self.limit {
            Some(limit) if limit.is_finite() && limit > 0.0 => (limit * LOW_WATER_RATIO).max(LOW_WATER_MIN),
            _ => LOW_WATER_MIN,
        }
    }

    pub fn exhausted(&self) -> bool {
        self.remaining.is_finite() && self.remaining <= self.low_water()
    }
}

/// One credential as a quota source sees it: which key to probe, and where.
#[derive(Debug, Clone)]
pub struct QuotaProbe {
    pub integration_id: String,
    pub label: String,
    pub base_url: String,
    pub api_key: String,
}

/// A provider that can report one credential's remaining allowance.
///
/// This is a sibling of [`crate::provider_usage::QuotaSource`] rather than a widening of it, on
/// purpose. `QuotaSource` answers "what is this *provider* down to", for the `/usage` screen, and its
/// one implementation resolves the provider's *active* credential itself. The scheduler needs the
/// opposite axis: every credential of the integration, addressed by label, with the base URL and key
/// handed in — it is planning across 35 keys at once, and it must be able to probe a key that is not
/// the selected one. Folding both into one trait would force every `/usage` source to grow a
/// per-label method it cannot answer.
#[async_trait]
pub trait CredentialQuotaSource: Send + Sync {
    /// The remaining allowance of one credential, or `None` when it cannot be read. Implementations
    /// swallow their own errors: a failed probe is "unknown", never a failed turn.
    async fn probe(&self, probe: &QuotaProbe) -> Option<CredentialQuota>;
}

/// The free way to read a key's allowance: `GET {baseURL}/models`, which costs no tokens and
/// returns the same `x-quota-*` headers as a completion.
pub struct ModelsEndpointQuota {
    http: Arc<dyn Http>,
}

impl Default for ModelsEndpointQuota {
    fn default() -> Self {
        ModelsEndpointQuota { http: Arc::new(ReqwestHttp::default()) }
    }
}

impl ModelsEndpointQuota {
    pub fn new(http: Arc<dyn Http>) -> Self {
        ModelsEndpointQuota { http }
    }
}

#[async_trait]
impl CredentialQuotaSource for ModelsEndpointQuota {
    async fn probe(&self, probe: &QuotaProbe) -> Option<CredentialQuota> {
        let url = format!("{}/models", probe.base_url.trim_end_matches('/'));
        let headers = vec![
            ("authorization".to_string(), format!("Bearer {}", probe.api_key)),
            ("user-agent".to_string(), quota_user_agent()),
            ("accept".to_string(), "application/json".to_string()),
        ];
        let response = self.http.get(&url, &headers).await.ok()?;
        quota_from_response(&response)
    }
}

/// Read `x-quota-*` out of a response. Split out so the parsing is testable without a transport.
pub fn quota_from_response(response: &Response) -> Option<CredentialQuota> {
    if !(200..300).contains(&response.status) {
        return None;
    }
    let limit = response.header("x-quota-limit").and_then(number);
    let used = response.header("x-quota-used").and_then(number);
    let remaining = response.header("x-quota-remaining").and_then(number).or_else(|| {
        let (limit, used) = (limit?, used?);
        Some((limit - used).max(0.0))
    })?;
    Some(CredentialQuota {
        remaining,
        limit,
        resets_at: response.header("x-quota-reset").and_then(reset_instant),
        source: "models-endpoint".into(),
    })
}

fn number(raw: &str) -> Option<f64> {
    raw.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// `x-quota-reset` as epoch ms. Providers disagree on the shape, so both an epoch (seconds or
/// milliseconds) and an RFC 3339 timestamp are accepted; anything else is simply unknown.
fn reset_instant(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    if let Ok(seconds) = raw.parse::<f64>() {
        if !seconds.is_finite() || seconds <= 0.0 {
            return None;
        }
        // Below 1e12 a value cannot be milliseconds (that would be 1970), so it is seconds.
        return Some(if seconds < 1e12 { seconds * 1000.0 } else { seconds });
    }
    chrono::DateTime::parse_from_rfc3339(raw).ok().map(|at| at.timestamp_millis() as f64)
}

/// One cached reading.
#[derive(Debug, Clone)]
struct Reading {
    /// `None` when the last probe failed: the key's quota is unknown, not zero.
    quota: Option<CredentialQuota>,
    read_at: f64,
}

/// Quota readings, one per credential, with the TTL that keeps the probe off the request path.
///
/// Held behind an `Arc` so a background probe can record its own result: the task owns a clone, not a
/// borrow of the [`Scheduler`], and therefore cannot outlive the data it writes to.
pub struct QuotaCache {
    ttl_ms: Mutex<f64>,
    readings: Mutex<HashMap<SlotKey, Reading>>,
    /// Probes in flight, so a turn with 35 keys starts each probe once.
    refreshing: Mutex<HashSet<SlotKey>>,
    probes: Arc<Semaphore>,
}

impl Default for QuotaCache {
    fn default() -> Self {
        QuotaCache {
            ttl_ms: Mutex::new(DEFAULT_QUOTA_TTL_MS),
            readings: Mutex::new(HashMap::new()),
            refreshing: Mutex::new(HashSet::new()),
            probes: Arc::new(Semaphore::new(PROBE_CONCURRENCY)),
        }
    }
}

impl QuotaCache {
    pub fn shared() -> Arc<QuotaCache> {
        Arc::new(QuotaCache::default())
    }
    pub fn set_ttl_ms(&self, ttl_ms: f64) {
        if ttl_ms.is_finite() && ttl_ms >= 0.0 {
            *self.ttl_ms.lock() = ttl_ms;
        }
    }

    pub fn ttl_ms(&self) -> f64 {
        *self.ttl_ms.lock()
    }

    /// The last reading, whatever its age.
    pub fn peek(&self, key: &SlotKey) -> Option<CredentialQuota> {
        self.readings.lock().get(key).and_then(|r| r.quota.clone())
    }

    /// The last reading with its timestamp and staleness, for health display. A failed probe
    /// (quota `None`) is unknown, not zero.
    pub fn peek_reading(&self, key: &SlotKey, now_ms: f64) -> Option<(CredentialQuota, f64, bool)> {
        let readings = self.readings.lock();
        let reading = readings.get(key)?;
        let quota = reading.quota.clone()?;
        let stale = now_ms - reading.read_at > *self.ttl_ms.lock();
        Some((quota, reading.read_at, stale))
    }

    /// Remaining tokens, when a reading is fresh enough to act on.
    pub fn remaining(&self, key: &SlotKey, now_ms: f64) -> Option<f64> {
        self.fresh(key, now_ms).and_then(|q| Some(q.remaining))
    }

    /// The fresh reading, if there is one.
    pub fn fresh(&self, key: &SlotKey, now_ms: f64) -> Option<CredentialQuota> {
        let readings = self.readings.lock();
        let reading = readings.get(key)?;
        let ttl = *self.ttl_ms.lock();
        let window = if reading.quota.is_some() { ttl } else { ttl.min(QUOTA_TTL_AFTER_FAILURE_MS) };
        (now_ms - reading.read_at <= window).then(|| reading.quota.clone()).flatten()
    }

    /// Whether a probe should be started for this key.
    pub fn needs_refresh(&self, key: &SlotKey, now_ms: f64) -> bool {
        let readings = self.readings.lock();
        let Some(reading) = readings.get(key) else { return true };
        let ttl = *self.ttl_ms.lock();
        let window = if reading.quota.is_some() { ttl } else { ttl.min(QUOTA_TTL_AFTER_FAILURE_MS) };
        now_ms - reading.read_at > window
    }

    /// Record a probe result. A failure records "unknown" with its own timestamp, so it is retried
    /// sooner than a success but not on every turn.
    pub fn record(&self, key: SlotKey, quota: Option<CredentialQuota>, now_ms: f64) {
        self.readings.lock().insert(key, Reading { quota, read_at: now_ms });
    }

    /// Take the "a probe is running for this key" flag, or `false` when one already is.
    fn begin(&self, key: &SlotKey) -> bool {
        self.refreshing.lock().insert(key.clone())
    }

    fn end(&self, key: &SlotKey) {
        self.refreshing.lock().remove(key);
    }

    /// Start a probe in the background. Returns whether one was started. Never blocks and never
    /// surfaces a failure: the reading simply stays unknown.
    ///
    /// Outside a tokio runtime (a unit test, a sync caller) nothing is spawned — the caller keeps the
    /// quota it has and the turn proceeds on health and slots alone.
    pub fn refresh_in_background(
        self: &Arc<QuotaCache>,
        source: Arc<dyn CredentialQuotaSource>,
        probe: QuotaProbe,
        now_ms: f64,
    ) -> bool {
        let key = SlotKey::new(probe.integration_id.clone(), probe.label.clone());
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return false };
        // Bounded fan-out: a probe that cannot start now is retried on the next turn.
        let Ok(permit) = self.probes.clone().try_acquire_owned() else { return false };
        if !self.begin(&key) {
            return false;
        }
        let cache = self.clone();
        handle.spawn(async move {
            let _permit = permit;
            let quota = source.probe(&probe).await;
            cache.record(key.clone(), quota, now_ms);
            cache.end(&key);
        });
        true
    }
}

/// One credential's state for the turn-start decision.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleEntry {
    pub label: String,
    /// The health registry has no live cooldown for this label on this model.
    pub available: bool,
    /// Local admission allows a request now (concurrency, RPM and backoff).
    pub has_slot: bool,
    /// `x-quota-remaining`, when it was read recently enough to trust.
    pub remaining: Option<f64>,
    /// `x-quota-limit`, for the low-water mark.
    pub limit: Option<f64>,
}

impl ScheduleEntry {
    pub fn new(label: impl Into<String>) -> ScheduleEntry {
        ScheduleEntry { label: label.into(), available: true, has_slot: true, remaining: None, limit: None }
    }

    pub fn with_quota(mut self, remaining: f64, limit: Option<f64>) -> ScheduleEntry {
        self.remaining = Some(remaining);
        self.limit = limit;
        self
    }

    pub fn with_slot(mut self, has_slot: bool) -> ScheduleEntry {
        self.has_slot = has_slot;
        self
    }

    pub fn with_available(mut self, available: bool) -> ScheduleEntry {
        self.available = available;
        self
    }

    /// Below the low-water mark, so the key should not start a new turn. An unknown quota is *not*
    /// exhausted: a probe that failed must never cost a turn its key.
    pub fn exhausted(&self) -> bool {
        let Some(remaining) = self.remaining else { return false };
        if !remaining.is_finite() {
            return false;
        }
        let low = match self.limit {
            Some(limit) if limit.is_finite() && limit > 0.0 => (limit * LOW_WATER_RATIO).max(LOW_WATER_MIN),
            _ => LOW_WATER_MIN,
        };
        remaining <= low
    }

    fn usable(&self) -> bool {
        self.available && self.has_slot && !self.exhausted()
    }

    /// `(known, remaining)` — a key with a known quota outranks one whose quota could not be read.
    fn rank(&self) -> (bool, f64) {
        (self.remaining.is_some(), self.remaining.unwrap_or(0.0))
    }
}

/// Why the current credential was left behind, for the transcript notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountReason {
    /// The current key still has headroom and a free slot: the turn stays on it.
    Sticky,
    Quota,
    NoSlot,
    Cooldown,
    Spread,
}

impl AccountReason {
    pub fn as_str(&self) -> &'static str {
        match self {
            AccountReason::Sticky => "sticky",
            AccountReason::Quota => "quota",
            AccountReason::NoSlot => "no_slot",
            AccountReason::Cooldown => "cooldown",
            AccountReason::Spread => "spread",
        }
    }

    /// The sentence the notice appends after the target.
    pub fn because(&self) -> &'static str {
        match self {
            AccountReason::Sticky => "it still has quota headroom and a free slot",
            AccountReason::Quota => "the current key has no quota headroom left for today",
            AccountReason::NoSlot => "the current key has no request capacity (concurrency, RPM or backoff)",
            AccountReason::Cooldown => "the current key is cooling down after a failure",
            AccountReason::Spread => "it has the most remaining quota of the keys that are free",
        }
    }
}

/// The chosen credential and why.
#[derive(Debug, Clone)]
pub struct Choice<'a> {
    pub entry: &'a ScheduleEntry,
    /// The current credential was kept.
    pub sticky: bool,
    pub why: AccountReason,
}

/// Every credential of one integration, in priority order, as the turn-start decision sees them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Schedule {
    pub entries: Vec<ScheduleEntry>,
    /// Label to prefer when entries tie on quota. Set by the turn-start rotation so a fleet of
    /// chats walks the whole credential pool instead of converging on the first usable key.
    pub prefer: Option<String>,
}

impl Schedule {
    pub fn new(entries: Vec<ScheduleEntry>) -> Schedule {
        Schedule { entries, prefer: None }
    }

    pub fn with_prefer(mut self, label: Option<String>) -> Schedule {
        self.prefer = label;
        self
    }

    /// Manual Retry-now admission override: the owner cut a queued wait short, so the
    /// serving credential's health-cooldown availability is overridden once — admission
    /// itself is not skipped. Only that one entry (the current key, else the
    /// highest-priority/selected one when nothing is bound yet) is marked available;
    /// `has_slot` (concurrency, RPM, slot-pool cooldowns incl. integration-wide `*`)
    /// and quota exhaustion still bind, and every other key's cooldown stands.
    pub fn admit_manual_resume(&mut self, current: Option<&str>) {
        let index = match current {
            Some(label) => self.entries.iter().position(|entry| entry.label == label),
            None => (!self.entries.is_empty()).then_some(0),
        };
        if let Some(entry) = index.and_then(|index| self.entries.get_mut(index)) {
            entry.available = true;
        }
    }

    /// Labels in priority order, used to advance the round-robin cursor.
    pub fn labels(&self) -> Vec<String> {
        self.entries.iter().map(|entry| entry.label.clone()).collect()
    }

    pub fn get(&self, label: &str) -> Option<&ScheduleEntry> {
        self.entries.iter().find(|entry| entry.label == label)
    }

    /// Which credential should serve. `None` when nothing is known (a keyless provider).
    ///
    /// A current key that can still run is always kept: `prefer` is a turn-start hint for a session
    /// with no usable key of its own, never an override of a healthy one.
    pub fn choose(&self, current: Option<&str>) -> Option<Choice<'_>> {
        // The key already serving is kept for as long as it can run. Staying is what keeps prompt
        // caching warm and stops one turn from paying a cold start per step; the rotation `prefer`
        // below is only a turn-start hint for a session that has no usable key of its own, never an
        // override of a healthy one. Leaving a key is the exhausted/cooling/no-slot path, below.
        if let Some(current) = current {
            if let Some(entry) = self.get(current) {
                if entry.usable() {
                    return Some(Choice { entry, sticky: true, why: AccountReason::Sticky });
                }
                let why = if !entry.available {
                    AccountReason::Cooldown
                } else if !entry.has_slot {
                    AccountReason::NoSlot
                } else {
                    AccountReason::Quota
                };
                return self.best(Some(current)).map(|entry| Choice { entry, sticky: false, why });
            }
            // The session's label is not one of this integration's credentials any more (removed, or
            // the provider changed): pick a fresh key below rather than keep an unknown one.
        }
        // Nothing to keep — a first turn, or a label that no longer exists. Start on the rotated
        // preference when it can run, else on the best free key. This is the spread that stops a
        // fleet of chats from converging on the same key.
        if let Some(prefer) = self.prefer.as_deref() {
            if let Some(entry) = self.get(prefer) {
                if entry.usable() {
                    return Some(Choice { entry, sticky: false, why: AccountReason::Spread });
                }
            }
        }
        self.best(current).map(|entry| Choice { entry, sticky: false, why: AccountReason::Spread })
    }

    /// The usable entry with the most remaining quota, ties broken by the rotated preference
    /// (when set) and then by priority order.
    fn best(&self, skip: Option<&str>) -> Option<&ScheduleEntry> {
        let mut best: Option<&ScheduleEntry> = None;
        for entry in self.entries.iter().filter(|entry| entry.usable() && Some(entry.label.as_str()) != skip) {
            let better = match best {
                None => true,
                Some(current) => {
                    let (known, remaining) = entry.rank();
                    let (best_known, best_remaining) = current.rank();
                    if known != best_known || remaining != best_remaining {
                        known > best_known || remaining > best_remaining
                    } else {
                        // Equal rank: the rotated preference wins. Without one, keep the first
                        // usable entry (the old behaviour, still exercised by unit tests).
                        self.prefer.as_deref() == Some(entry.label.as_str())
                            && self.prefer.as_deref() != Some(current.label.as_str())
                    }
                }
            };
            if better {
                best = Some(entry);
            }
        }
        best
    }
}

/// Everything one turn-start decision needs from the world.
pub struct PlanRequest<'a> {
    pub integration_id: &'a str,
    /// The provider the model is served by (health keys use it, the integration does not).
    pub provider_id: &'a str,
    pub model_id: &'a str,
    /// The provider's `settings.baseURL`, when it declares one.
    pub base_url: Option<&'a str>,
    /// Every stored credential, so a probe can be handed the key it is charged to.
    pub credentials: &'a [Credential],
    pub health: &'a health::Health,
    /// The integration's labels, in priority order (selected first).
    pub labels: Vec<String>,
}

/// The scheduler: the slot pool, the quota cache and the chooser.
///
/// One per [`crate::app::App`], which is one per process (server, TUI host, one-shot CLI), so the
/// pool is process-wide in the sense that matters: every session and every request in the process
/// shares it.
pub struct Scheduler {
    pool: Arc<SlotPool>,
    cache: Arc<QuotaCache>,
    source: Mutex<Arc<dyn CredentialQuotaSource>>,
    /// Per-integration round-robin cursor, shared by every session in the process. On providers
    /// where each key reports the same quota, `Schedule::best` always picks the first usable
    /// label — which is `accounts_of`' active key — so a fleet of chats converges on one key.
    /// Advancing a cursor on each turn start spreads those ties across the whole credential pool.
    rotation: Mutex<HashMap<String, u64>>,
    assignments: Mutex<HashMap<(String, String), String>>,
}

impl Scheduler {
    pub fn new() -> Arc<Scheduler> {
        Scheduler::with_pool(SlotPool::shared())
    }

    /// A scheduler over a specific pool (tests: a smaller limit).
    pub fn with_pool(pool: Arc<SlotPool>) -> Arc<Scheduler> {
        Arc::new(Scheduler {
            pool,
            cache: QuotaCache::shared(),
            source: Mutex::new(Arc::new(ModelsEndpointQuota::default())),
            rotation: Mutex::new(HashMap::new()),
            assignments: Mutex::new(HashMap::new()),
        })
    }

    /// A scheduler with an injected quota source (tests: no network).
    pub fn with_source(pool: Arc<SlotPool>, source: Arc<dyn CredentialQuotaSource>) -> Arc<Scheduler> {
        Arc::new(Scheduler {
            pool, cache: QuotaCache::shared(), source: Mutex::new(source),
            rotation: Mutex::new(HashMap::new()), assignments: Mutex::new(HashMap::new()),
        })
    }

    pub fn pool(&self) -> Arc<SlotPool> {
        self.pool.clone()
    }

    pub fn cache(&self) -> &Arc<QuotaCache> {
        &self.cache
    }

    /// Replace the quota source (tests, embedders).
    pub fn set_source(&self, source: Arc<dyn CredentialQuotaSource>) {
        *self.source.lock() = source;
    }

    pub fn set_ttl_ms(&self, ttl_ms: f64) {
        self.cache.set_ttl_ms(ttl_ms);
    }

    /// Build the turn-start view of one integration: per-label health, free slots and quota, with a
    /// background probe for anything stale.
    pub fn plan(&self, request: PlanRequest<'_>, now_ms: f64) -> Schedule {
        let mut entries = Vec::with_capacity(request.labels.len());
        let source = self.source.lock().clone();
        for label in &request.labels {
            let key = SlotKey::new(request.integration_id, label.clone());
            let entry = ScheduleEntry {
                label: label.clone(),
                available: request.health.available(
                    &health::Key::new(request.provider_id, Some(label.clone()), request.model_id),
                    now_ms,
                ),
                has_slot: self.pool.has_free(&key),
                remaining: self.cache.remaining(&key, now_ms),
                limit: self.cache.fresh(&key, now_ms).and_then(|quota| quota.limit),
            };
            if self.cache.needs_refresh(&key, now_ms) {
                if let (Some(base_url), Some(api_key)) = (request.base_url, api_key(request.credentials, request.integration_id, label)) {
                    self.cache.refresh_in_background(
                        source.clone(),
                        QuotaProbe {
                            integration_id: request.integration_id.to_string(),
                            label: label.clone(),
                            base_url: base_url.to_string(),
                            api_key: api_key.to_string(),
                        },
                        now_ms,
                    );
                }
            }
            entries.push(entry);
        }
        Schedule::new(entries)
    }

    /// Advance this integration's round-robin cursor and return the next label to prefer when
    /// [`Schedule::best`] ties on quota. Called once per turn start, not per probe: a fleet of
    /// chats and subagents then walks the whole credential pool instead of hammering one key.
    pub fn next_rotation(&self, integration_id: &str, labels: &[String]) -> Option<String> {
        if labels.is_empty() {
            return None;
        }
        // Sort so the cycle is stable even as `accounts_of` reorders labels when a different
        // credential becomes active. Without it, a moving list plus a moving cursor can skip
        // keys; with it, one advance always lands on the next label in a fixed order.
        let mut labels: Vec<&String> = labels.iter().collect();
        labels.sort();
        let mut rotation = self.rotation.lock();
        let cursor = rotation.entry(integration_id.to_string()).or_insert(0);
        let start = (*cursor as usize) % labels.len();
        *cursor = cursor.wrapping_add(1);
        Some(labels[start].clone())
    }

    /// Serialize fresh assignments before any request starts. Without this small reservation,
    /// simultaneous children all see zero in-flight requests and can choose the same key.
    pub fn prefer_session(&self, session: &str, integration: &str, schedule: &Schedule, current: Option<&str>) -> Option<String> {
        let mut assignments = self.assignments.lock();
        let key = (session.to_string(), integration.to_string());
        if let Some(current) = current.filter(|label| schedule.get(label).is_some_and(|e| e.usable())) {
            assignments.insert(key, current.to_string());
            return Some(current.to_string());
        }
        let load = |label: &str| (
            self.pool.in_flight(&SlotKey::new(integration, label)),
            assignments.iter().filter(|((_, i), l)| i == integration && l.as_str() == label).count(),
        );
        let least = schedule.entries.iter().filter(|e| e.usable()).map(|e| load(&e.label)).min()?;
        let labels = schedule.entries.iter().filter(|e| e.usable() && load(&e.label) == least)
            .map(|e| e.label.clone()).collect::<Vec<_>>();
        let label = self.next_rotation(integration, &labels)?;
        assignments.insert(key, label.clone());
        Some(label)
    }
}

/// The stored API key of one label, when the credential is a plain key (an OAuth or external
/// credential has no key to send to a models endpoint).
fn api_key<'a>(credentials: &'a [Credential], integration_id: &str, label: &str) -> Option<&'a str> {
    credentials
        .iter()
        .find(|credential| credential.integration_id == integration_id && credential.label == label)
        .and_then(|credential| match &credential.value {
            CredentialValue::Key { key, .. } => Some(key.as_str()),
            _ => None,
        })
}

/// Record an account move in the log. **Not** in the transcript: with a pool of rotating credentials
/// a move happens on nearly every turn, so a synthetic message per move buried the conversation. The
/// switch itself is unchanged; only its narration went away. Silent for a sticky choice, because a
/// turn that stays where it is is not a move.
pub fn log_move(session_id: &str, from: Option<&str>, to: &str, why: AccountReason) {
    if why == AccountReason::Sticky {
        return;
    }
    let from = from.unwrap_or("the selected key");
    tracing::debug!(
        sessionID = %session_id,
        from = %from,
        to = %to,
        reason = why.as_str(),
        "scheduler: account moved because {}",
        why.because()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn rpm_is_separate_from_quota_and_wait_is_cancellable() {
        let pool = SlotPool::new(5);
        let key = SlotKey::new("p", "one");
        pool.configure(&key, AccountLimits { concurrency: Some(5.try_into().unwrap()), rpm: Some(1.try_into().unwrap()) });
        drop(pool.acquire_blocking(&key).await);
        assert!(!pool.has_free(&key), "finished HTTP still spent this minute's RPM token");
        let cancel = CancellationToken::new();
        let waiting = pool.acquire(&key, &cancel);
        tokio::pin!(waiting);
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        tokio::time::advance(std::time::Duration::from_secs(59)).await;
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        cancel.cancel();
        assert!(waiting.await.is_none());
        tokio::time::advance(std::time::Duration::from_secs(1)).await;
        assert!(pool.has_free(&key));
        assert!(pool.acquire(&key, &CancellationToken::new()).await.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn retry_after_blocks_only_the_failed_scope_and_is_not_shortened() {
        let pool = SlotPool::new(1);
        let a = SlotKey::new("p", "a");
        let b = SlotKey::new("p", "b");
        pool.cool_down(a.clone(), std::time::Duration::from_secs(3600));
        assert!(!pool.has_free(&a));
        assert!(pool.has_free(&b), "credential-specific limit allows failover");
        tokio::time::advance(std::time::Duration::from_secs(901)).await;
        assert!(!pool.has_free(&a), "Retry-After exceeds exponential backoff cap");
        pool.cool_down(SlotKey::new("p", "*"), std::time::Duration::from_secs(20));
        assert!(!pool.has_free(&b), "provider overload does not sweep credentials");
        let cancel = CancellationToken::new();
        let waiting = pool.acquire(&b, &cancel);
        tokio::pin!(waiting);
        assert!(futures::poll!(waiting.as_mut()).is_pending());
        cancel.cancel();
        assert!(waiting.await.is_none());
        tokio::time::advance(std::time::Duration::from_secs(20)).await;
        assert!(pool.has_free(&b));
        assert!(!pool.has_free(&a));
    }

    #[tokio::test(start_paused = true)]
    async fn an_ambiguous_limit_allows_one_alternate_then_treats_capacity_as_shared() {
        let pool = SlotPool::new(5);
        let delay = std::time::Duration::from_secs(60);
        assert!(pool.ambiguous_rate_limit("p", "a", delay));
        assert!(!pool.ambiguous_rate_limit("p", "b", delay));
        assert!(!pool.ambiguous_rate_limit("p", "c", delay), "do not sweep the remaining keys");
        assert!(pool.ambiguous_rate_limit("other", "b", delay), "independent integration");
        tokio::time::advance(delay).await;
        assert!(pool.ambiguous_rate_limit("p", "b", delay));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn forty_six_fresh_assignments_spread_and_healthy_sessions_stay() {
        let scheduler = Scheduler::new();
        let schedule = Schedule::new((1..=46).map(|n| ScheduleEntry::new(format!("Key {n:02}"))).collect());
        let barrier = Arc::new(tokio::sync::Barrier::new(46));
        let mut tasks = tokio::task::JoinSet::new();
        let mut assigned = HashMap::new();
        for n in 0..46 {
            let (scheduler, schedule, barrier) = (scheduler.clone(), schedule.clone(), barrier.clone());
            tasks.spawn(async move {
                let session = format!("session-{n}");
                barrier.wait().await;
                let label = scheduler.prefer_session(&session, "p", &schedule, None).unwrap();
                (session, label)
            });
        }
        while let Some(result) = tasks.join_next().await {
            let (session, label) = result.unwrap();
            assigned.insert(session, label);
        }
        assert_eq!(assigned.values().collect::<HashSet<_>>().len(), 46);
        for (session, label) in &assigned {
            assert_eq!(scheduler.prefer_session(session, "p", &schedule, Some(label)).as_ref(), Some(label));
        }
    }

    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use serde_json::json;

    fn key(label: &str) -> SlotKey {
        SlotKey::new("hms3", label)
    }

    fn response(status: u16, headers: &[(&str, &str)]) -> Response {
        Response {
            status,
            body: String::new(),
            headers: headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), (*v).to_string())).collect(),
        }
    }

    // ---- slot pool -----------------------------------------------------------------------------

    #[tokio::test]
    async fn five_permits_are_handed_out_and_the_sixth_waits() {
        let pool = SlotPool::new(DEFAULT_SLOTS);
        let k = key("Key 01");
        let mut held = Vec::new();
        for _ in 0..DEFAULT_SLOTS {
            held.push(pool.acquire_blocking(&k).await);
        }
        assert_eq!(pool.in_flight(&k), DEFAULT_SLOTS);
        assert!(!pool.has_free(&k), "a full key advertises no free slot");

        // The sixth caller queues instead of failing: it is still pending after a moment.
        let waiting = pool.acquire_blocking(&k);
        let pending = tokio::time::timeout(std::time::Duration::from_millis(50), waiting).await;
        assert!(pending.is_err(), "the sixth request waits for a slot");

        // Releasing one lets it through.
        let released = held.pop().expect("one permit to release");
        drop(released);
        let sixth = tokio::time::timeout(std::time::Duration::from_millis(500), pool.acquire_blocking(&k))
            .await
            .expect("the queued request is served as soon as a slot frees");
        assert_eq!(pool.in_flight(&k), DEFAULT_SLOTS);
        drop(sixth);
    }

    #[tokio::test]
    async fn a_dropped_wait_releases_nothing_and_a_dropped_permit_releases_its_slot() {
        let pool = SlotPool::new(1);
        let cancel = CancellationToken::new();
        let k = key("Key 02");
        let permit = pool.acquire(&k, &cancel).await.expect("first slot");
        assert_eq!(pool.in_flight(&k), 1);

        // A waiter that is cancelled before it resolves must not consume a permit…
        let waiter = pool.acquire(&k, &cancel);
        let cancelled = tokio::time::timeout(std::time::Duration::from_millis(20), waiter).await;
        assert!(cancelled.is_err(), "the waiter is queued");
        cancel.cancel();
        let outcome = tokio::time::timeout(std::time::Duration::from_millis(200), pool.acquire(&k, &cancel)).await;
        assert!(matches!(outcome, Ok(None)), "a cancelled wait returns no permit");
        assert_eq!(pool.in_flight(&k), 1, "the cancelled wait leaked nothing");

        // …and dropping the held permit gives the slot back.
        drop(permit);
        assert_eq!(pool.in_flight(&key("Key 02")), 0);
        assert!(pool.has_free(&key("Key 02")));
    }

    #[tokio::test]
    async fn the_pool_is_per_integration_and_per_label() {
        let pool = SlotPool::new(1);
        let _a = pool.acquire_blocking(&SlotKey::new("hms3", "Key 01")).await;
        // Another label of the same integration, and the same label on another integration, are free.
        assert!(pool.has_free(&SlotKey::new("hms3", "Key 02")));
        assert!(pool.has_free(&SlotKey::new("numes", "Key 01")));
        assert!(!pool.has_free(&SlotKey::new("hms3", "Key 01")));
    }

    // ---- quota ---------------------------------------------------------------------------------

    #[test]
    fn quota_headers_are_read_from_the_models_response() {
        let quota = quota_from_response(&response(
            200,
            &[
                ("x-quota-limit", "500000000"),
                ("x-quota-used", "480000000"),
                ("x-quota-remaining", "20000000"),
                ("x-quota-reset", "1793491200"),
            ],
        ))
        .expect("the headers are the whole point");
        assert_eq!(quota.remaining, 20_000_000.0);
        assert_eq!(quota.limit, Some(500_000_000.0));
        assert_eq!(quota.resets_at, Some(1_793_491_200_000.0), "epoch seconds become milliseconds");
        assert!(!quota.exhausted());

        // Remaining can be derived when only the limit and the usage are sent.
        let derived = quota_from_response(&response(200, &[("x-quota-limit", "100"), ("x-quota-used", "90")])).unwrap();
        assert_eq!(derived.remaining, 10.0);
        assert_eq!(derived.resets_at, None);

        // A failure is "unknown", not zero: the turn must not be failed over a probe.
        assert!(quota_from_response(&response(503, &[("x-quota-remaining", "0")])).is_none());
        assert!(quota_from_response(&response(200, &[])).is_none());
        // A hostile value is ignored rather than poisoning a comparison.
        assert!(quota_from_response(&response(200, &[("x-quota-remaining", "NaN")])).is_none());
    }

    #[test]
    fn a_reset_header_in_rfc3339_is_understood_too() {
        let at = reset_instant("2026-11-28T00:00:00Z").expect("an ISO timestamp");
        assert_eq!(at, 1_795_824_000_000.0);
        assert_eq!(reset_instant("not a date"), None);
        assert_eq!(reset_instant("0"), None);
    }

    #[test]
    fn exhaustion_is_relative_to_the_allowance_with_an_absolute_floor() {
        let big = CredentialQuota { remaining: 4_000_000.0, limit: Some(500_000_000.0), resets_at: None, source: "t".into() };
        assert!(big.exhausted(), "4M of 500M is below 2% (10M)");
        assert_eq!(big.low_water(), 10_000_000.0);

        let small = CredentialQuota { remaining: 4_000_000.0, limit: Some(10_000_000.0), resets_at: None, source: "t".into() };
        assert!(!small.exhausted(), "2% of 10M is 200k, so the 1M floor applies");
        assert_eq!(small.low_water(), 1_000_000.0);

        let unknown_limit = CredentialQuota { remaining: 500_000.0, limit: None, resets_at: None, source: "t".into() };
        assert!(unknown_limit.exhausted());
    }

    #[test]
    fn the_cache_holds_a_reading_for_its_ttl_and_retries_a_failure_sooner() {
        let cache = QuotaCache::default();
        let key = key("Key 03");
        let now = 1_000_000.0;
        assert!(cache.needs_refresh(&key, now), "nothing read yet");
        assert_eq!(cache.remaining(&key, now), None);

        let quota = CredentialQuota { remaining: 7.0, limit: Some(10.0), resets_at: None, source: "t".into() };
        cache.record(key.clone(), Some(quota.clone()), now);
        assert_eq!(cache.remaining(&key, now + 59_000.0), Some(7.0));
        assert!(!cache.needs_refresh(&key, now + 59_000.0));
        assert_eq!(cache.remaining(&key, now + 61_000.0), None, "stale readings are not acted on");
        assert!(cache.needs_refresh(&key, now + 61_000.0));

        // A failed probe records "unknown", retried after the short window rather than the full TTL.
        let failed_at = now + 120_000.0;
        cache.record(key.clone(), None, failed_at);
        assert!(!cache.needs_refresh(&key, failed_at + 5_000.0));
        assert!(cache.needs_refresh(&key, failed_at + 20_000.0));
        assert_eq!(cache.remaining(&key, failed_at + 5_000.0), None, "a failure is unknown, never zero");
    }

    // ---- choosing ------------------------------------------------------------------------------

    fn schedule(entries: Vec<ScheduleEntry>) -> Schedule {
        Schedule::new(entries)
    }

    #[test]
    fn a_rotated_preference_never_takes_a_healthy_key_away() {
        // The bug this pins: `prefer` used to be consulted before the current key, so a session
        // with a perfectly good key hopped to the cursor's label on every step — one cold start and
        // one "account scheduler moved" notice per step. A healthy key must win over rotation.
        let labels: Vec<String> = (1..=5).map(|n| format!("Key {n:02}")).collect();
        let scheduler = Scheduler::with_pool(SlotPool::new(5));
        for _ in 0..10 {
            let prefer = scheduler.next_rotation("100milionseek", &labels).unwrap();
            let plan = schedule(
                labels
                    .iter()
                    .map(|label| ScheduleEntry::new(label.clone()).with_quota(20_000_000.0, Some(500_000_000.0)))
                    .collect(),
            )
            .with_prefer(Some(prefer));
            let choice = plan.choose(Some("Key 03")).expect("a choice");
            assert!(choice.sticky, "a rotated cursor must not move a session off a healthy key");
            assert_eq!(choice.entry.label, "Key 03");
            assert_eq!(choice.why, AccountReason::Sticky);
        }
    }

    #[test]
    fn a_rotated_preference_still_picks_the_first_key_of_a_fresh_session() {
        let labels: Vec<String> = (1..=5).map(|n| format!("Key {n:02}")).collect();
        let scheduler = Scheduler::with_pool(SlotPool::new(5));
        let mut seen = Vec::new();
        for _ in 0..5 {
            let prefer = scheduler.next_rotation("100milionseek", &labels).unwrap();
            let plan = schedule(
                labels
                    .iter()
                    .map(|label| ScheduleEntry::new(label.clone()).with_quota(20_000_000.0, Some(500_000_000.0)))
                    .collect(),
            )
            .with_prefer(Some(prefer));
            // A fresh session has no serving key yet, so the rotation decides where it starts.
            let choice = plan.choose(None).expect("a choice");
            assert!(!choice.sticky);
            seen.push(choice.entry.label.clone());
        }
        assert_eq!(seen, labels, "consecutive fresh sessions still spread across the pool");
    }

    #[test]
    fn a_rotated_preference_breaks_quota_ties_in_turn() {
        let labels: Vec<String> = (1..=5).map(|n| format!("Key {n:02}")).collect();
        let scheduler = Scheduler::with_pool(SlotPool::new(5));
        let mut seen = Vec::new();
        for _ in 0..5 {
            let prefer = scheduler.next_rotation("100milionseek", &labels).unwrap();
            let plan = schedule(
                labels
                    .iter()
                    .map(|label| ScheduleEntry::new(label.clone()).with_quota(20_000_000.0, Some(500_000_000.0)))
                    .collect(),
            )
            .with_prefer(Some(prefer.clone()));
            let choice = plan.choose(Some("Key 06")).expect("a choice");
            assert!(!choice.sticky, "a rotated turn start is never sticky");
            seen.push(choice.entry.label.clone());
        }
        assert_eq!(seen, labels, "each turn starts on a different key when quota ties");
    }

    #[test]
    fn a_healthy_current_key_with_headroom_and_a_slot_is_kept() {
        let plan = schedule(vec![
            ScheduleEntry::new("Key 15").with_quota(400_000_000.0, Some(500_000_000.0)),
            ScheduleEntry::new("Key 01").with_quota(490_000_000.0, Some(500_000_000.0)),
        ]);
        let choice = plan.choose(Some("Key 15")).expect("a choice");
        assert!(choice.sticky, "stickiness keeps prompt caching and per-chat continuity");
        assert_eq!(choice.entry.label, "Key 15");
    }

    #[test]
    fn an_exhausted_current_key_moves_to_the_key_with_the_most_remaining() {
        let plan = schedule(vec![
            ScheduleEntry::new("Key 15").with_quota(2_000_000.0, Some(500_000_000.0)),
            ScheduleEntry::new("Key 01").with_quota(300_000_000.0, Some(500_000_000.0)),
            ScheduleEntry::new("Key 02").with_quota(450_000_000.0, Some(500_000_000.0)),
        ]);
        let choice = plan.choose(Some("Key 15")).expect("a choice");
        assert!(!choice.sticky);
        assert_eq!(choice.why, AccountReason::Quota);
        assert_eq!(choice.entry.label, "Key 02", "the most remaining quota wins");
    }

    #[test]
    fn a_current_key_with_no_free_slot_moves_and_a_cooling_key_moves() {
        let plan = schedule(vec![
            ScheduleEntry::new("Key 15").with_quota(400_000_000.0, None).with_slot(false),
            ScheduleEntry::new("Key 01").with_quota(100_000_000.0, None),
        ]);
        let choice = plan.choose(Some("Key 15")).unwrap();
        assert_eq!((choice.entry.label.as_str(), choice.why), ("Key 01", AccountReason::NoSlot));

        let plan = schedule(vec![
            ScheduleEntry::new("Key 15").with_quota(400_000_000.0, None).with_available(false),
            ScheduleEntry::new("Key 01"),
        ]);
        let choice = plan.choose(Some("Key 15")).unwrap();
        assert_eq!((choice.entry.label.as_str(), choice.why), ("Key 01", AccountReason::Cooldown));
    }

    #[test]
    fn an_unknown_quota_is_not_exhausted_and_ranks_below_a_known_one() {
        let plan = schedule(vec![
            ScheduleEntry::new("Key 15").with_quota(3_000_000.0, Some(500_000_000.0)),
            ScheduleEntry::new("Key 01"),
        ]);
        // Key 01's quota could not be read: it is a candidate, not a dead key.
        let choice = plan.choose(Some("Key 15")).unwrap();
        assert_eq!(choice.entry.label, "Key 01");
        assert!(!choice.entry.exhausted());

        // But a key with a known allowance outranks an unknown one.
        let plan = schedule(vec![ScheduleEntry::new("Key 01"), ScheduleEntry::new("Key 02").with_quota(50_000_000.0, None)]);
        assert_eq!(plan.choose(Some("nobody")).unwrap().entry.label, "Key 02");
    }

    #[test]
    fn when_nothing_is_usable_the_current_key_is_kept_so_the_request_queues() {
        let plan = schedule(vec![
            ScheduleEntry::new("Key 15").with_slot(false).with_quota(400_000_000.0, None),
            ScheduleEntry::new("Key 01").with_slot(false),
        ]);
        assert!(plan.choose(Some("Key 15")).is_none(), "no free slot anywhere: wait for one");

        let exhausted = schedule(vec![
            ScheduleEntry::new("Key 15").with_quota(0.0, Some(500_000_000.0)),
            ScheduleEntry::new("Key 01").with_quota(1.0, Some(500_000_000.0)),
        ]);
        assert!(exhausted.choose(Some("Key 15")).is_none(), "every key is spent: keep the turn where it is");

        // A keyless provider has no labels at all.
        assert!(schedule(vec![]).choose(None).is_none());
    }

    // ---- planning ------------------------------------------------------------------------------

    struct CountingSource {
        calls: AtomicUsize,
        quota: Option<CredentialQuota>,
    }

    #[async_trait]
    impl CredentialQuotaSource for CountingSource {
        async fn probe(&self, _probe: &QuotaProbe) -> Option<CredentialQuota> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.quota.clone()
        }
    }

    fn credential(integration: &str, label: &str) -> Credential {
        Credential {
            id: format!("{integration}-{label}"),
            integration_id: integration.into(),
            label: label.into(),
            value: CredentialValue::key("sk-test"),
            active: None,
        }
    }

    #[tokio::test]
    async fn planning_marks_health_slots_and_quota_and_probes_in_the_background() {
        let scheduler = Scheduler::with_pool(SlotPool::new(5));
        let source = Arc::new(CountingSource {
            calls: AtomicUsize::new(0),
            quota: Some(CredentialQuota { remaining: 12.0, limit: Some(100.0), resets_at: None, source: "test".into() }),
        });
        scheduler.set_source(source.clone());

        let credentials = [credential("hms3", "Key 01"), credential("hms3", "Key 02")];
        let mut health = health::Health::default();
        health.record_failure(health::Key::new("hms3", Some("Key 02".into()), "m1"), health::State::RateLimited, "provider.rate-limit", 9_000.0, 1_000.0);

        // Key 01 is busy, so only Key 02 could take a new request — and it is cooling down.
        let mut held = Vec::new();
        for _ in 0..5 {
            held.push(scheduler.pool().acquire_blocking(&SlotKey::new("hms3", "Key 01")).await);
        }
        let plan = scheduler.plan(
            PlanRequest {
                integration_id: "hms3",
                provider_id: "hms3",
                model_id: "m1",
                base_url: Some("https://example.test/v1"),
                credentials: &credentials,
                health: &health,
                labels: vec!["Key 01".into(), "Key 02".into()],
            },
            5_000.0,
        );
        assert_eq!(plan.entries.len(), 2);
        assert!(!plan.entries[0].has_slot, "Key 01 is at its limit");
        assert!(plan.entries[1].available == false, "Key 02 is cooling down");
        assert_eq!(plan.entries[0].remaining, None, "nothing has been read yet");

        // The probe runs in the background; give it a moment, then the reading is there. Both keys
        // were stale, so both were probed — once each, not once per label per call.
        for _ in 0..100 {
            if plan_fresh(&scheduler, "Key 01") && plan_fresh(&scheduler, "Key 02") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(plan_fresh(&scheduler, "Key 01"), "the background probe recorded a reading");
        assert!(plan_fresh(&scheduler, "Key 02"), "the cooling key's quota is read too");
        assert_eq!(source.calls.load(Ordering::SeqCst), 2, "each key is probed once per turn");

        // A second plan inside the TTL reuses the reading instead of probing again.
        let plan = scheduler.plan(
            PlanRequest {
                integration_id: "hms3",
                provider_id: "hms3",
                model_id: "m1",
                base_url: Some("https://example.test/v1"),
                credentials: &credentials,
                health: &health,
                labels: vec!["Key 01".into()],
            },
            5_000.0,
        );
        assert_eq!(plan.entries[0].remaining, Some(12.0));
        assert_eq!(source.calls.load(Ordering::SeqCst), 2, "a fresh reading is not re-probed");
        drop(held);
    }

    fn plan_fresh(scheduler: &Scheduler, label: &str) -> bool {
        scheduler.cache().remaining(&SlotKey::new("hms3", label), 5_000.0).is_some()
    }

    #[tokio::test]
    async fn a_provider_without_a_base_url_or_a_key_is_never_probed() {
        let scheduler = Scheduler::with_pool(SlotPool::new(5));
        let source = Arc::new(CountingSource { calls: AtomicUsize::new(0), quota: None });
        scheduler.set_source(source.clone());
        // An OAuth credential has no key to send to a models endpoint.
        let oauth = Credential {
            id: "x".into(),
            integration_id: "hms3".into(),
            label: "Key 01".into(),
            value: CredentialValue::Oauth { method_id: "m".into(), refresh: String::new(), access: "a".into(), expires: 0, metadata: None },
            active: None,
        };
        let health = health::Health::default();
        scheduler.plan(
            PlanRequest {
                integration_id: "hms3",
                provider_id: "hms3",
                model_id: "m1",
                base_url: Some("https://example.test/v1"),
                credentials: &[oauth],
                health: &health,
                labels: vec!["Key 01".into()],
            },
            5_000.0,
        );
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        assert_eq!(source.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_models_endpoint_probe_sends_the_key_and_an_honest_user_agent() {
        // The transport is injectable, so this test needs no network: it asserts on the request the
        // probe would send and on the headers it reads back.
        struct Fixed;
        #[async_trait]
        impl Http for Fixed {
            async fn get(&self, url: &str, headers: &[(String, String)]) -> Result<Response, String> {
                assert_eq!(url, "https://example.test/v1/models");
                assert!(headers.iter().any(|(k, v)| k == "authorization" && v == "Bearer sk-test"));
                assert!(
                    headers.iter().any(|(k, v)| k == "user-agent" && v.starts_with("rally/") && !v.contains("curl")),
                    "quota probes identify as Rally, never impersonate another client: {headers:?}"
                );
                Ok(Response {
                    status: 200,
                    body: json!({"data": []}).to_string(),
                    headers: vec![
                        ("x-quota-limit".into(), "500000000".into()),
                        ("x-quota-remaining".into(), "123".into()),
                    ],
                })
            }
        }
        let source = ModelsEndpointQuota::new(Arc::new(Fixed));
        let quota = futures::executor::block_on(source.probe(&QuotaProbe {
            integration_id: "hms3".into(),
            label: "Key 01".into(),
            base_url: "https://example.test/v1/".into(),
            api_key: "sk-test".into(),
        }))
        .expect("a quota");
        assert_eq!(quota.remaining, 123.0);
    }
    #[tokio::test(start_paused = true)]
    async fn retry_now_clears_one_credential_cooldown_but_not_concurrency() {
        let pool = SlotPool::new(1);
        let key = SlotKey::new("p", "one");
        pool.cool_down(key.clone(), std::time::Duration::from_secs(3600));
        let signal = crate::coordinator::RetrySignal::new();
        let cancel = CancellationToken::new();
        assert!(!signal.notify_parked(), "nothing parked yet: no honest resume");
        let waiting = pool.acquire_resumable(&key, &cancel, Some(signal.clone()));
        tokio::pin!(waiting);
        assert!(futures::poll!(&mut waiting).is_pending(), "parked on the cooldown");
        assert!(signal.is_parked());
        assert!(signal.notify_parked());
        let permit = waiting.await.expect("retry now resumed the acquire");
        assert!(!signal.is_parked(), "parked guard dropped with the wait");
        // Concurrency still binds: a second acquire queues on the semaphore, is
        // not claimed as a resumable park, and retry-now does not break the limit.
        let second = pool.acquire_resumable(&key, &cancel, Some(signal.clone()));
        tokio::pin!(second);
        assert!(futures::poll!(&mut second).is_pending());
        assert!(!signal.notify_parked(), "semaphore queue is not a resumable park");
        assert!(futures::poll!(&mut second).is_pending(), "retry now does not break the slot limit");
        drop(permit);
        assert!(second.await.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn clear_cooldown_never_removes_the_integration_wide_cooldown() {
        let pool = SlotPool::new(1);
        let one = SlotKey::new("p", "one");
        let two = SlotKey::new("p", "two");
        pool.cool_down(one.clone(), std::time::Duration::from_secs(3600));
        pool.cool_down(SlotKey::new("p", "*"), std::time::Duration::from_secs(3600));
        // Scoped clear: this credential only; `*` keeps every key parked.
        pool.clear_cooldown(&one);
        assert!(!pool.has_free(&one), "integration-wide cooldown survives a scoped clear");
        assert!(!pool.has_free(&two));
        // Even naming `*` directly is refused.
        pool.clear_cooldown(&SlotKey::new("p", "*"));
        assert!(!pool.has_free(&two), "`*` cannot be cleared as one credential");
        // Retry now on a parked acquire likewise clears only its own key.
        let signal = crate::coordinator::RetrySignal::new();
        let cancel = CancellationToken::new();
        let waiting = pool.acquire_resumable(&two, &cancel, Some(signal.clone()));
        tokio::pin!(waiting);
        assert!(futures::poll!(&mut waiting).is_pending());
        assert!(signal.notify_parked());
        assert!(futures::poll!(&mut waiting).is_pending(), "retry now does not clear `*`");
        cancel.cancel();
        assert!(waiting.await.is_none());
        tokio::time::advance(std::time::Duration::from_secs(3600)).await;
        assert!(pool.has_free(&one) && pool.has_free(&two), "both expire on schedule");
    }

    #[tokio::test(start_paused = true)]
    async fn retry_now_does_not_break_a_configured_rpm_limit() {
        let pool = SlotPool::new(5);
        let key = SlotKey::new("p", "one");
        pool.configure(&key, AccountLimits { concurrency: None, rpm: Some(1.try_into().unwrap()) });
        drop(pool.acquire_blocking(&key).await);
        let signal = crate::coordinator::RetrySignal::new();
        let cancel = CancellationToken::new();
        let waiting = pool.acquire_resumable(&key, &cancel, Some(signal.clone()));
        tokio::pin!(waiting);
        assert!(futures::poll!(&mut waiting).is_pending(), "parked on RPM");
        assert!(signal.notify_parked());
        assert!(futures::poll!(&mut waiting).is_pending(), "RPM binds after retry now");
        tokio::time::advance(std::time::Duration::from_secs(60)).await;
        assert!(waiting.await.is_some());
    }

    #[test]
    fn manual_resume_admission_overrides_only_the_serving_key_cooldown() {
        // Serving key cooling but with a slot: admitted. Other key stays cooling.
        let mut schedule = Schedule::new(vec![
            ScheduleEntry::new("one").with_available(false),
            ScheduleEntry::new("two").with_available(false),
        ]);
        schedule.admit_manual_resume(Some("one"));
        assert_eq!(schedule.choose(Some("one")).map(|c| c.entry.label.as_str()), Some("one"));
        assert!(!schedule.get("two").unwrap().available, "other cooldowns stand");

        // No slot (concurrency/RPM/`*`): availability override does not admit.
        let mut schedule = Schedule::new(vec![
            ScheduleEntry::new("one").with_available(false).with_slot(false),
        ]);
        schedule.admit_manual_resume(Some("one"));
        assert!(schedule.choose(Some("one")).is_none(), "concurrency/RPM still bind");

        // Nothing bound yet: only the highest-priority entry is overridden.
        let mut schedule = Schedule::new(vec![
            ScheduleEntry::new("one").with_available(false),
            ScheduleEntry::new("two").with_available(false),
        ]);
        schedule.admit_manual_resume(None);
        assert!(schedule.get("one").unwrap().available);
        assert!(!schedule.get("two").unwrap().available);
    }
}
