//! Durable research admission: per-response search/fetch rounds, per-human-turn actual
//! provider attempts and in-flight bounds, and the aggregate inline evidence budget.
//!
//! The logical human turn is anchored to the newest human `user` message, so a retry, a
//! compaction, an automatic continuation or a process restart reconstructs the same turn and
//! its debits, while a new human input (including an explicit steer) starts a fresh allowance.
//! Each call is bound to the turn that admitted it: a provider or evidence hook for old
//! in-flight work never re-assigns its debit to a newer anchor.
//!
//! Policies are per session, so one location's configuration can never disable or weaken
//! another's. The journal lives in rally's own SQLite kv store; the in-memory copy is a cache
//! and the stored record is the source of truth. A journal that cannot be read or written
//! fails closed: no research runs on a defaulted budget.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use rally_schema::types::{Effect, PermissionRule};
use rally_storage::Database;
use rally_tools::research::{
    AttemptDecision, EvidenceGrant, EvidenceRequest, ProviderAttempt, ResearchAdmission, ResearchCall, ResearchCallDecision,
    ResearchCallGate, ResearchLimit, ResearchManifest, ResearchOperation, ResearchPermit, ResearchPublication, ResearchRequest,
    ResearchSettlement, ResearchSource, TransportRequest,
};

const SESSION_KEY_PREFIX: &str = "research:session:";
/// Turns kept per session: the current one plus recent history for duplicate call IDs.
const MAX_TURNS: usize = 4;
/// Denominator defaults when an inline byte budget is set without a per-round call cap.
const DEFAULT_SEARCH_CALLS: u64 = 8;
const DEFAULT_FETCH_CALLS: u64 = 4;

fn session_key(session_id: &str) -> String {
    format!("{SESSION_KEY_PREFIX}{session_id}")
}

/// Resolved research policy. Every bound is optional; `None` leaves that dimension unbounded.
/// It is serialized with the turn it was frozen into, so a restart cannot widen or narrow work
/// that was already in flight.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResearchPolicy {
    pub enabled: bool,
    pub max_rounds_per_turn: Option<u64>,
    pub max_searches_per_round: Option<u64>,
    pub max_fetches_per_round: Option<u64>,
    pub max_in_flight_per_turn: Option<u64>,
    pub max_in_flight_per_provider: Option<u64>,
    pub max_inline_bytes_per_round: Option<u64>,
    pub max_provider_attempts_per_turn: Option<u64>,
    pub fallback_enabled: bool,
    pub fallback_max_attempts: Option<u64>,
    pub fallback_providers: Vec<String>,
}

impl Default for ResearchPolicy {
    fn default() -> Self {
        // Fallback is on unless explicitly disabled: keyless web search must
        // survive one provider being limited or down with no setup at all.
        Self {
            enabled: false,
            max_rounds_per_turn: None,
            max_searches_per_round: None,
            max_fetches_per_round: None,
            max_in_flight_per_turn: None,
            max_in_flight_per_provider: None,
            max_inline_bytes_per_round: None,
            max_provider_attempts_per_turn: None,
            fallback_enabled: true,
            fallback_max_attempts: None,
            fallback_providers: Vec::new(),
        }
    }
}

impl ResearchPolicy {
    /// Resolve the additive `research` configuration object. Absent or `enabled: false` is the
    /// unchanged, unbounded behavior; provider fallback stays on unless
    /// `research.fallback.enabled` is explicitly `false`.
    pub fn from_config(config: Option<&rally_config::schema::Research>) -> Self {
        let Some(config) = config else { return Self::default() };
        let fallback = config.fallback.as_ref();
        Self {
            enabled: config.enabled.unwrap_or(false),
            max_rounds_per_turn: config.max_rounds_per_turn,
            max_searches_per_round: config.max_searches_per_round,
            max_fetches_per_round: config.max_fetches_per_round,
            max_in_flight_per_turn: config.max_in_flight_per_turn,
            max_in_flight_per_provider: config.max_in_flight_per_provider,
            max_inline_bytes_per_round: config.max_inline_bytes_per_round,
            max_provider_attempts_per_turn: config.max_provider_attempts_per_turn,
            fallback_enabled: fallback.and_then(|f| f.enabled).unwrap_or(true),
            fallback_max_attempts: fallback.and_then(|f| f.max_attempts),
            fallback_providers: fallback.and_then(|f| f.providers.clone()).unwrap_or_default(),
        }
    }

    pub fn active(&self) -> bool {
        self.enabled
    }
}

/// One admitted model response. The first research admission of an epoch consumes one round.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct EpochRecord {
    id: String,
    rounds_consumed: bool,
    searches: u64,
    fetches: u64,
    calls: u64,
    /// Inline evidence bytes already reserved by this response's admitted calls.
    #[serde(default)]
    inline_reserved: u64,
    /// Evidence bytes already published through outermost Code Mode results.
    #[serde(default)]
    published: u64,
}

/// Terminal or in-progress disposition of one call ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Disposition {
    /// Admitted by round admission, not yet started.
    Admitted,
    /// An actual operation started (or was charged).
    Running,
    /// The operation returned; its terminal outcome was published.
    Settled,
    /// Refused by a limit; a terminal not-executed outcome was published.
    Deferred,
    /// Admitted but interrupted (cancellation or restart) before settling.
    Interrupted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CallRecord {
    epoch: String,
    operation: ResearchOperation,
    disposition: Disposition,
    detail: Option<String>,
    limit: Option<ResearchLimit>,
    /// Deterministic inline evidence share of this call.
    share: u64,
    /// Inline evidence bytes already charged to this call.
    charged: u64,
    /// Mandatory envelope bytes charged to this call, outside the evidence share.
    #[serde(default)]
    envelope_charged: u64,
    /// Actual provider attempts charged to this call.
    attempts: u32,
    /// A local stored-source read, not a network operation.
    #[serde(default)]
    local: bool,
}

/// Durable budget state of one logical human turn.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TurnRecord {
    id: String,
    anchor: String,
    rounds: u64,
    attempts: u64,
    inline_bytes: u64,
    omitted_bytes: u64,
    /// Mandatory envelope bytes published across the turn (separately bounded per call).
    #[serde(default)]
    envelope_bytes: u64,
    epoch: Option<EpochRecord>,
    calls: BTreeMap<String, CallRecord>,
    /// Every unique source seen this turn, in first-seen order. Never pruned: the compact
    /// entries are the pinned total, so an overflow cannot be silent.
    sources: Vec<ResearchSource>,
    attempt_keys: BTreeSet<String>,
    /// The policy frozen when this turn first ran: a later config change applies to the next
    /// human turn, never to work already in flight.
    #[serde(default)]
    policy: Option<ResearchPolicy>,
}

impl TurnRecord {
    /// This turn's frozen policy, or the current one for a turn created before freezing.
    fn effective_policy(&self, fallback: &ResearchPolicy) -> ResearchPolicy {
        self.policy.clone().unwrap_or_else(|| fallback.clone())
    }
}

/// The whole durable journal of one session.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SessionResearch {
    current: Option<String>,
    /// Oldest first. Pruned to [`MAX_TURNS`], never the current turn.
    turns: BTreeMap<String, TurnRecord>,
}

/// A cached journal, or why this session can no longer admit research.
enum Cached {
    Ready(SessionResearch),
    Unavailable(String),
}

/// The anchor message of a logical turn: the newest human `user` message. Its ID is durable, so
/// a retry, compaction, continuation or restart reconstructs the same turn.
fn anchor(db: &Database, session_id: &str) -> Result<String, String> {
    use rusqlite::OptionalExtension;
    db.with(|conn| {
        let mut statement =
            conn.prepare("SELECT id FROM session_message WHERE session_id = ?1 AND type = 'user' ORDER BY seq DESC LIMIT 1")?;
        statement.query_row([session_id], |row| row.get::<_, String>(0)).optional()
    })
    .map(|found| found.unwrap_or_else(|| "session".to_string()))
    .map_err(|error| format!("research turn anchor is unavailable: {error}"))
}

/// The current turn for this anchor, creating it when a new human input arrived. A turn's policy
/// is frozen at creation.
fn current_turn(state: &mut SessionResearch, anchor: &str, policy: &ResearchPolicy) -> String {
    if let Some(current) = state.current.clone()
        && state.turns.get(&current).is_some_and(|turn| turn.anchor == anchor)
    {
        return current;
    }
    let id = format!("turn_{anchor}");
    if !state.turns.contains_key(&id) {
        state.turns.insert(
            id.clone(),
            TurnRecord { id: id.clone(), anchor: anchor.to_string(), policy: Some(policy.clone()), ..TurnRecord::default() },
        );
    }
    state.current = Some(id.clone());
    prune(state);
    id
}

/// The turn that admitted `call_id`, if any: old in-flight work keeps its own turn's budget.
fn turn_of_call(state: &SessionResearch, call_id: &str) -> Option<String> {
    state.turns.values().rev().find(|turn| turn.calls.contains_key(call_id)).map(|turn| turn.id.clone())
}

fn prune(state: &mut SessionResearch) {
    while state.turns.len() > MAX_TURNS {
        let Some(oldest) = state.turns.keys().next().cloned() else { break };
        if state.current.as_deref() == Some(oldest.as_str()) {
            break;
        }
        state.turns.remove(&oldest);
    }
}

/// Base per-call share when the per-round ceilings are known.
fn inline_share(policy: &ResearchPolicy) -> u64 {
    match policy.max_inline_bytes_per_round {
        None => u64::MAX,
        Some(bytes) => {
            let calls = policy
                .max_searches_per_round
                .unwrap_or(DEFAULT_SEARCH_CALLS)
                .saturating_add(policy.max_fetches_per_round.unwrap_or(DEFAULT_FETCH_CALLS))
                .max(1);
            bytes / calls
        }
    }
}

/// Reserve this call's inline evidence share from the response's remaining budget. Works for any
/// partial configuration: with no call cap the reservation is monotonic, so unlimited calls can
/// never exceed the round's B in total.
fn reserve_inline(policy: &ResearchPolicy, epoch: &mut EpochRecord) -> u64 {
    let Some(bytes) = policy.max_inline_bytes_per_round else { return u64::MAX };
    let remaining = bytes.saturating_sub(epoch.inline_reserved);
    let share = match (policy.max_searches_per_round, policy.max_fetches_per_round) {
        // Unlimited calls: each reserves half of what remains, so the geometric sum stays
        // within B while later calls still get a share.
        (None, None) => remaining / 2,
        _ => inline_share(policy).min(remaining),
    };
    epoch.inline_reserved = epoch.inline_reserved.saturating_add(share);
    share
}

/// Round admission: charge one search/fetch slot of the call's epoch. Returns the call's inline
/// share, or the limit that refused it (recorded under the original call ID).
fn admit_round(policy: &ResearchPolicy, turn: &mut TurnRecord, call: &ResearchCall) -> Result<u64, (ResearchLimit, String)> {
    let policy = turn.effective_policy(policy);
    let policy = &policy;
    if let Some(record) = turn.calls.get(&call.call_id) {
        return match record.disposition {
            Disposition::Admitted => Ok(record.share),
            Disposition::Deferred => {
                Err((record.limit.unwrap_or(ResearchLimit::Replayed), record.detail.clone().unwrap_or_default()))
            }
            _ => Err((ResearchLimit::Replayed, "this call ID already ran in this turn; reissue it with a new ID".into())),
        };
    }
    let epoch_id = call.message_id.clone();
    if turn.epoch.as_ref().map(|epoch| epoch.id.as_str()) != Some(epoch_id.as_str()) {
        if policy.max_rounds_per_turn.is_some_and(|max| turn.rounds >= max) {
            let detail = format!("this human turn has used {} research rounds", turn.rounds);
            return Err(defer(turn, call, ResearchLimit::TurnRounds, detail));
        }
        turn.epoch = Some(EpochRecord { id: epoch_id, ..EpochRecord::default() });
    }
    let (searches, fetches) = turn.epoch.as_ref().map(|epoch| (epoch.searches, epoch.fetches)).unwrap_or_default();
    match call.operation {
        ResearchOperation::Search => {
            if let Some(max) = policy.max_searches_per_round
                && searches >= max
            {
                return Err(defer(turn, call, ResearchLimit::RoundSearches, format!("this response already admitted {max} searches")));
            }
        }
        ResearchOperation::Fetch => {
            if let Some(max) = policy.max_fetches_per_round
                && fetches >= max
            {
                return Err(defer(turn, call, ResearchLimit::RoundFetches, format!("this response already admitted {max} fetches")));
            }
        }
    }
    let epoch = turn.epoch.as_mut().expect("epoch was set above");
    if !epoch.rounds_consumed {
        epoch.rounds_consumed = true;
        turn.rounds += 1;
    }
    epoch.calls += 1;
    match call.operation {
        ResearchOperation::Search => epoch.searches += 1,
        ResearchOperation::Fetch => epoch.fetches += 1,
    }
    let share = reserve_inline(policy, epoch);
    turn.calls.insert(
        call.call_id.clone(),
        CallRecord {
            epoch: call.message_id.clone(),
            operation: call.operation,
            disposition: Disposition::Admitted,
            detail: None,
            limit: None,
            share,
            charged: 0,
            envelope_charged: 0,
            attempts: 0,
            local: false,
        },
    );
    Ok(share)
}

fn defer(turn: &mut TurnRecord, call: &ResearchCall, limit: ResearchLimit, detail: String) -> (ResearchLimit, String) {
    turn.calls.insert(
        call.call_id.clone(),
        CallRecord {
            epoch: call.message_id.clone(),
            operation: call.operation,
            disposition: Disposition::Deferred,
            detail: Some(detail.clone()),
            limit: Some(limit),
            share: 0,
            charged: 0,
            envelope_charged: 0,
            attempts: 0,
            local: false,
        },
    );
    (limit, detail)
}

/// Phase-1 outcome of actual admission.
enum Plan {
    Admit,
    Defer { limit: ResearchLimit, detail: String },
}

/// The in-process half of admission: the durable journal plus per-turn semaphores.
pub struct ResearchControls {
    db: Database,
    /// Per-session policy: one location's configuration never mutates another's.
    policies: Mutex<HashMap<String, ResearchPolicy>>,
    sessions: Mutex<HashMap<String, Cached>>,
    /// `(session, turn)` → `(configured limit, semaphore)`.
    semaphores: Mutex<HashMap<String, (u64, Arc<Semaphore>)>>,
    /// The strictest shared provider-transport ceiling resolved so far. It only tightens: a
    /// later location's looser config never widens the in-flight bound of an earlier one.
    provider_limit: Mutex<Option<u64>>,
}

impl ResearchControls {
    pub fn new(db: Database) -> Self {
        Self {
            db,
            policies: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            semaphores: Mutex::new(HashMap::new()),
            provider_limit: Mutex::new(None),
        }
    }

    /// Resolve a session's policy. Absent is the unchanged, unbounded behavior.
    pub fn set_policy(&self, session_id: &str, policy: ResearchPolicy) {
        self.policies.lock().insert(session_id.to_string(), policy);
    }

    pub fn policy_for(&self, session_id: &str) -> ResearchPolicy {
        self.policies.lock().get(session_id).cloned().unwrap_or_default()
    }

    /// The policy governing `call_id` (or the current turn when it has no record yet): the
    /// turn's frozen policy, never a later session-wide change. Falls back to the requested
    /// policy only when the session has no journaled turn. A journal error is returned so the
    /// caller fails closed instead of ignoring corrupt state.
    fn governing(&self, session_id: &str, anchor: &str, call_id: Option<&str>) -> Result<ResearchPolicy, String> {
        self.access(session_id, false, |state, requested| {
            let turn_id = call_id
                .and_then(|id| turn_of_call(state, id))
                .unwrap_or_else(|| current_turn(state, anchor, requested));
            state
                .turns
                .get(&turn_id)
                .map(|turn| turn.effective_policy(requested))
                .unwrap_or_else(|| requested.clone())
        })
    }

    /// The governing policy of the session's current turn, for provider-facing configuration.
    pub fn policy_for_turn(&self, session_id: &str) -> Result<ResearchPolicy, String> {
        let anchor = anchor(&self.db, session_id)?;
        self.governing(session_id, &anchor, None)
    }

    /// Apply the provider-facing dimensions of `policy` to the location's web search service.
    /// The `websearch` selection enum is untouched.
    pub fn configure_websearch(&self, websearch: &rally_tools::websearch::WebSearch, policy: &ResearchPolicy) {
        use rally_tools::websearch::FallbackPolicy;
        websearch.set_fallback_policy(FallbackPolicy {
            enabled: policy.fallback_enabled,
            max_attempts: policy.fallback_max_attempts.map(|value| value.min(u32::MAX as u64) as u32),
            providers: policy.fallback_providers.clone(),
        });
        // Mutate the service's shared limiter instead of replacing it, so permits already in
        // flight from another session stay on the same handle. The ceiling only tightens: a
        // later location's looser configuration never widens an earlier bound.
        let effective = {
            let mut floor = self.provider_limit.lock();
            let requested = policy.max_in_flight_per_provider;
            *floor = match (*floor, requested) {
                (Some(current), Some(requested)) => Some(current.min(requested)),
                (Some(current), None) => Some(current),
                (None, requested) => requested,
            };
            *floor
        };
        websearch.concurrency().set_limit(effective.map(|limit| usize::try_from(limit).unwrap_or(usize::MAX)));
    }

    fn load(db: &Database, session_id: &str) -> Result<SessionResearch, String> {
        match db.kv_get(&session_key(session_id)) {
            Ok(None) => Ok(SessionResearch::default()),
            Ok(Some(value)) => serde_json::from_value(value)
                .map_err(|error| format!("research journal for this session is corrupt and will not be defaulted: {error}")),
            Err(error) => Err(format!("research journal read failed: {error}")),
        }
    }

    fn persist(db: &Database, session_id: &str, state: &SessionResearch) -> Result<(), String> {
        let value = serde_json::to_value(state).map_err(|error| format!("research journal encode failed: {error}"))?;
        db.kv_set(&session_key(session_id), &value)
            .map_err(|error| format!("research journal write failed: {error}"))
    }

    /// A fresh process must not replay work an earlier one left running: the journal entry is
    /// settled as interrupted instead. Unsent admitted work is treated the same way.
    fn settle_interrupted(state: &mut SessionResearch) {
        for turn in state.turns.values_mut() {
            for call in turn.calls.values_mut() {
                if matches!(call.disposition, Disposition::Running | Disposition::Admitted) {
                    call.disposition = Disposition::Interrupted;
                    call.detail = Some("interrupted before this process started; not replayed".into());
                }
            }
        }
    }

    /// Run `f` against the session's journal under its lock. A write is persisted before it is
    /// trusted; a failed read or write marks the session unavailable for this process and every
    /// later admission fails closed.
    fn access<T>(&self, session_id: &str, write: bool, f: impl FnOnce(&mut SessionResearch, &ResearchPolicy) -> T) -> Result<T, String> {
        let policy = self.policy_for(session_id);
        let mut sessions = self.sessions.lock();
        if !sessions.contains_key(session_id) {
            let cached = match Self::load(&self.db, session_id) {
                Ok(mut state) => {
                    Self::settle_interrupted(&mut state);
                    if state.turns.is_empty() {
                        // Nothing journaled yet: the inactive-default path stays write-free.
                        Cached::Ready(state)
                    } else {
                        match Self::persist(&self.db, session_id, &state) {
                            Ok(()) => Cached::Ready(state),
                            Err(error) => Cached::Unavailable(error),
                        }
                    }
                }
                Err(error) => Cached::Unavailable(error),
            };
            sessions.insert(session_id.to_string(), cached);
        }
        let mut failure = None;
        let out = match sessions.get_mut(session_id).expect("session journal cached") {
            Cached::Unavailable(reason) => return Err(reason.clone()),
            Cached::Ready(state) => {
                let out = f(state, &policy);
                if write
                    && let Err(error) = Self::persist(&self.db, session_id, state)
                {
                    failure = Some(error);
                }
                out
            }
        };
        if let Some(error) = failure {
            sessions.insert(session_id.to_string(), Cached::Unavailable(error.clone()));
            return Err(error);
        }
        Ok(out)
    }

    /// Wait for one in-flight slot of this logical turn under `limit`.
    async fn acquire(&self, session_id: &str, anchor: &str, limit: Option<u64>) -> Result<Option<OwnedSemaphorePermit>, String> {
        let Some(limit) = limit else { return Ok(None) };
        let key = format!("{session_id}\u{0}{anchor}");
        let semaphore = {
            let mut map = self.semaphores.lock();
            let existing = map.get(&key).map(|(existing, semaphore)| (*existing, semaphore.clone()));
            match existing {
                Some((existing, semaphore)) if existing == limit => semaphore,
                _ => {
                    let semaphore = Arc::new(Semaphore::new(limit.min(usize::MAX as u64) as usize));
                    map.insert(key, (limit, semaphore.clone()));
                    semaphore
                }
            }
        };
        semaphore.acquire_owned().await.map(Some).map_err(|_| "research concurrency limit closed".to_string())
    }

    /// Actual-operation admission, shared by direct calls and nested Code Mode calls after the
    /// real tool was resolved. It journals the call and consumes a round; actual transport
    /// attempts are charged at the transport boundary.
    pub async fn admit_actual(&self, request: ResearchRequest) -> ResearchAdmission {
        let anchor = match anchor(&self.db, &request.session_id) {
            Ok(anchor) => anchor,
            Err(error) => return ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, error),
        };
        let governing = match self.governing(&request.session_id, &anchor, Some(&request.call_id)) {
            Ok(policy) => policy,
            Err(error) => return ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, error),
        };
        if !governing.active() {
            return ResearchAdmission::admitted();
        }
        let call = ResearchCall {
            session_id: request.session_id.clone(),
            message_id: request.message_id.clone(),
            call_id: request.call_id.clone(),
            operation: request.operation,
        };
        let plan = match self.access(&request.session_id, true, |state, _requested| {
            let turn_id = turn_of_call(state, &call.call_id).unwrap_or_else(|| current_turn(state, &anchor, &governing));
            let turn = state.turns.get_mut(&turn_id).expect("current turn exists");
            let Some(record) = turn.calls.get(&call.call_id).cloned() else {
                if request.local {
                    // A stored-source read: reserve this response's evidence share, but do not
                    // consume a network round or attempt.
                    if turn.epoch.as_ref().map(|epoch| epoch.id.as_str()) != Some(call.message_id.as_str()) {
                        turn.epoch = Some(EpochRecord { id: call.message_id.clone(), ..EpochRecord::default() });
                    }
                    let policy = turn.effective_policy(&governing);
                    let share = reserve_inline(&policy, turn.epoch.as_mut().expect("epoch exists"));
                    turn.calls.insert(
                        call.call_id.clone(),
                        CallRecord {
                            epoch: call.message_id.clone(),
                            operation: call.operation,
                            disposition: Disposition::Running,
                            detail: None,
                            limit: None,
                            share,
                            charged: 0,
                            envelope_charged: 0,
                            attempts: 0,
                            local: true,
                        },
                    );
                    return Plan::Admit;
                }
                return match admit_round(&governing, turn, &call) {
                    Ok(_) => {
                        if let Some(record) = turn.calls.get_mut(&call.call_id) {
                            record.disposition = Disposition::Running;
                        }
                        Plan::Admit
                    }
                    Err((limit, detail)) => Plan::Defer { limit, detail },
                };
            };
            match record.disposition {
                Disposition::Admitted => {
                    // The before-hooks may retarget a call (search -> fetch). The actual
                    // operation still has to fit its own round ceiling: a retarget never
                    // bypasses the fetch cap.
                    if record.operation != call.operation {
                        if !charge_retarget(&governing, turn, &call, &record) {
                            let limit = match call.operation {
                                ResearchOperation::Search => ResearchLimit::RoundSearches,
                                ResearchOperation::Fetch => ResearchLimit::RoundFetches,
                            };
                            return Plan::Defer {
                                limit,
                                detail: format!("the call was retargeted to {} after admission and that response's allowance is spent", call.operation.as_str()),
                            };
                        }
                    }
                    if let Some(record) = turn.calls.get_mut(&call.call_id) {
                        record.disposition = Disposition::Running;
                        record.operation = call.operation;
                    }
                    Plan::Admit
                }
                Disposition::Deferred => {
                    Plan::Defer { limit: record.limit.unwrap_or(ResearchLimit::Replayed), detail: record.detail.unwrap_or_default() }
                }
                _ => Plan::Defer {
                    limit: ResearchLimit::Replayed,
                    detail: "this call ID already ran in this turn; reissue it with a new ID".into(),
                },
            }
        }) {
            Ok(plan) => plan,
            Err(error) => return ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, error),
        };
        match plan {
            Plan::Admit => ResearchAdmission::admitted(),
            Plan::Defer { limit, detail } => ResearchAdmission::deferred(limit, detail),
        }
    }

    /// Charge one actual network request at the transport boundary (a URL fetch or a nested Code
    /// Mode fetch), holding an in-flight slot until its body completes, fails or is cancelled.
    /// Local source reads and listings never reach this.
    pub async fn transport(&self, request: TransportRequest) -> ResearchAdmission {
        let anchor = match anchor(&self.db, &request.session_id) {
            Ok(anchor) => anchor,
            Err(error) => return ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, error),
        };
        let governing = match self.governing(&request.session_id, &anchor, Some(&request.call_id)) {
            Ok(policy) => policy,
            Err(error) => return ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, error),
        };
        if !governing.active() {
            return ResearchAdmission::admitted();
        }
        let slot = match self.acquire(&request.session_id, &anchor, governing.max_in_flight_per_turn).await {
            Ok(slot) => slot,
            Err(error) => return ResearchAdmission::deferred(ResearchLimit::Concurrency, error),
        };
        let charged = self.access(&request.session_id, true, |state, _requested| {
            let turn_id = turn_of_call(state, &request.call_id).unwrap_or_else(|| current_turn(state, &anchor, &governing));
            let turn = state.turns.get_mut(&turn_id).expect("current turn exists");
            let policy = turn.effective_policy(&governing);
            if let Some(max) = policy.max_provider_attempts_per_turn
                && turn.attempts >= max
            {
                return Err(format!("this human turn has used {max} actual provider attempts"));
            }
            turn.attempts += 1;
            if let Some(record) = turn.calls.get_mut(&request.call_id) {
                record.attempts += 1;
            }
            Ok(())
        });
        match charged {
            Ok(Ok(())) => ResearchAdmission::Admitted(ResearchPermit::on_release(move || drop(slot))),
            Ok(Err(reason)) => ResearchAdmission::deferred(ResearchLimit::TurnAttempts, reason),
            Err(reason) => ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, reason),
        }
    }

    /// Charge one additional actual request of an already-admitted operation (a followed
    /// redirect target). No in-flight slot is taken: the operation's guard already holds it.
    pub async fn transport_hop(&self, request: TransportRequest) -> ResearchAdmission {
        let anchor = match anchor(&self.db, &request.session_id) {
            Ok(anchor) => anchor,
            Err(error) => return ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, error),
        };
        let governing = match self.governing(&request.session_id, &anchor, Some(&request.call_id)) {
            Ok(policy) => policy,
            Err(error) => return ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, error),
        };
        if !governing.active() {
            return ResearchAdmission::admitted();
        }
        let charged = self.access(&request.session_id, true, |state, _requested| {
            let turn_id = turn_of_call(state, &request.call_id).unwrap_or_else(|| current_turn(state, &anchor, &governing));
            let turn = state.turns.get_mut(&turn_id).expect("current turn exists");
            let policy = turn.effective_policy(&governing);
            if let Some(max) = policy.max_provider_attempts_per_turn
                && turn.attempts >= max
            {
                return Err(format!("this human turn has used {max} actual provider attempts"));
            }
            turn.attempts += 1;
            if let Some(record) = turn.calls.get_mut(&request.call_id) {
                record.attempts += 1;
            }
            Ok(())
        });
        match charged {
            Ok(Ok(())) => ResearchAdmission::admitted(),
            Ok(Err(reason)) => ResearchAdmission::deferred(ResearchLimit::TurnAttempts, reason),
            Err(reason) => ResearchAdmission::deferred(ResearchLimit::JournalUnavailable, reason),
        }
    }

    /// Charge one actual provider attempt (every fallback is charged) and hold a slot for its
    /// request. Called by the web search service through its attempt hook.
    pub async fn provider_attempt(&self, attempt: ProviderAttempt) -> AttemptDecision {
        let anchor = match anchor(&self.db, &attempt.session_id) {
            Ok(anchor) => anchor,
            Err(error) => return AttemptDecision::Deny { reason: error },
        };
        let governing = match self.governing(&attempt.session_id, &anchor, Some(&attempt.call_id)) {
            Ok(policy) => policy,
            Err(error) => return AttemptDecision::Deny { reason: error },
        };
        if !governing.active() {
            return AttemptDecision::allow_unbounded();
        }
        let slot = match self.acquire(&attempt.session_id, &anchor, governing.max_in_flight_per_turn).await {
            Ok(slot) => slot,
            Err(error) => return AttemptDecision::Deny { reason: error },
        };
        let context = attempt.context.clone();
        let call_id = attempt.call_id.clone();
        let charged = self.access(&attempt.session_id, true, |state, _requested| {
            let turn_id = turn_of_call(state, &call_id).unwrap_or_else(|| current_turn(state, &anchor, &governing));
            let turn = state.turns.get_mut(&turn_id).expect("current turn exists");
            let policy = turn.effective_policy(&governing);
            let key = format!("{call_id}:{}:{}", context.provider_id, context.attempt);
            if turn.attempt_keys.contains(&key) {
                // A repeated delivery must not send the same request again; it is not a free retry.
                return Err("this provider attempt was already delivered and will not be repeated".to_string());
            }
            if let Some(max) = policy.max_provider_attempts_per_turn
                && turn.attempts >= max
            {
                return Err(format!("this human turn has used {max} actual provider attempts"));
            }
            turn.attempts += 1;
            turn.attempt_keys.insert(key);
            if let Some(record) = turn.calls.get_mut(&call_id) {
                record.attempts += 1;
            }
            Ok(())
        });
        match charged {
            Ok(Ok(())) => AttemptDecision::Allow(ResearchPermit::on_release(move || drop(slot))),
            Ok(Err(reason)) => AttemptDecision::Deny { reason },
            Err(reason) => AttemptDecision::Deny { reason },
        }
    }

    /// Reserve inline evidence for one result and record its source provenance, even when no
    /// inline budget is configured (the manifest must not depend on B).
    pub fn evidence(&self, request: EvidenceRequest) -> EvidenceGrant {
        let anchor = match anchor(&self.db, &request.session_id) {
            Ok(anchor) => anchor,
            Err(_) => return EvidenceGrant::bounded(0),
        };
        let governing = match self.governing(&request.session_id, &anchor, Some(&request.call_id)) {
            Ok(policy) => policy,
            Err(_) => return EvidenceGrant::bounded(0),
        };
        if !governing.active() {
            return EvidenceGrant::unbounded();
        }
        match self.access(&request.session_id, true, |state, _requested| {
            let turn_id = turn_of_call(state, &request.call_id).unwrap_or_else(|| current_turn(state, &anchor, &governing));
            let turn = state.turns.get_mut(&turn_id).expect("current turn exists");
            let policy = turn.effective_policy(&governing);
            if let Some(source) = request.source.clone() {
                if let Some(existing) = turn.sources.iter_mut().find(|existing| existing.source_id == source.source_id) {
                    *existing = source;
                } else {
                    // Never pruned: the compact entry is the pinned total, so an overflow
                    // cannot be silent. Duplicate IDs update in place.
                    turn.sources.push(source);
                }
            }
            if policy.max_inline_bytes_per_round.is_none() {
                return EvidenceGrant::unbounded();
            }
            let Some(record) = turn.calls.get(&request.call_id) else {
                return EvidenceGrant::bounded(0);
            };
            let available = usize::try_from(record.share.saturating_sub(record.charged)).unwrap_or(usize::MAX);
            let granted = request.inline_bytes.min(available);
            let overflow = request.inline_bytes - granted;
            // Mandatory envelope bytes (source ID, header, omission notice) are accounted
            // separately: B bounds evidence, the envelope has its own fixed per-call bound.
            let envelope = if request.source.is_some() {
                let already = usize::try_from(record.envelope_charged).unwrap_or(usize::MAX);
                let envelope_available = rally_tools::research::ENVELOPE_BYTES_PER_CALL.saturating_sub(already);
                overflow.min(envelope_available)
            } else {
                0
            };
            if let Some(record) = turn.calls.get_mut(&request.call_id) {
                record.charged += granted as u64;
                record.envelope_charged += envelope as u64;
            }
            turn.inline_bytes += granted as u64;
            turn.envelope_bytes += envelope as u64;
            turn.omitted_bytes += (overflow - envelope) as u64;
            EvidenceGrant::bounded_with_envelope(granted, envelope)
        }) {
            Ok(grant) => grant,
            Err(_) => EvidenceGrant::bounded(0),
        }
    }

    /// Record a call's terminal outcome. Only an admitted/running call changes; a deferred call
    /// keeps its original limit and a settled one is never overwritten. Runs regardless of the
    /// current policy so a config change cannot strand in-flight work.
    pub fn settle(&self, settlement: ResearchSettlement) {
        let _ = self.access(&settlement.session_id, true, |state, _| {
            for turn in state.turns.values_mut().rev() {
                if let Some(record) = turn.calls.get_mut(&settlement.call_id) {
                    if matches!(record.disposition, Disposition::Admitted | Disposition::Running) {
                        record.disposition = match settlement.outcome {
                            rally_tools::research::ResearchOutcome::Completed
                            | rally_tools::research::ResearchOutcome::Failed => Disposition::Settled,
                            rally_tools::research::ResearchOutcome::Cancelled
                            | rally_tools::research::ResearchOutcome::Interrupted => Disposition::Interrupted,
                        };
                    }
                    return;
                }
            }
        });
    }

    /// This call's remaining inline evidence share, for a fetch tool that selects passages itself.
    pub fn inline_budget(&self, session_id: &str, call_id: &str) -> Option<u64> {
        let anchor = match anchor(&self.db, session_id) {
            Ok(anchor) => anchor,
            Err(_) => return Some(0),
        };
        let governing = match self.governing(session_id, &anchor, Some(call_id)) {
            Ok(policy) => policy,
            Err(_) => return Some(0),
        };
        if !governing.active() || governing.max_inline_bytes_per_round.is_none() {
            return None;
        }
        match self.access(session_id, false, |state, _requested| {
            let turn_id = turn_of_call(state, call_id).unwrap_or_else(|| current_turn(state, &anchor, &governing));
            let turn = state.turns.get(&turn_id)?;
            let record = turn.calls.get(call_id)?;
            Some(record.share.saturating_sub(record.charged))
        }) {
            Ok(value) => value.or(Some(0)),
            Err(_) => Some(0),
        }
    }

    /// Reserve aggregate evidence for one outermost publication (Code Mode's final result,
    /// after plugin rewrites). The pool is what this response reserved for its research calls;
    /// direct call charges already consume their shares, so a program can publish only the rest.
    pub fn publish(&self, request: ResearchPublication) -> EvidenceGrant {
        let anchor = match anchor(&self.db, &request.session_id) {
            Ok(anchor) => anchor,
            Err(_) => return EvidenceGrant::bounded(0),
        };
        let governing = match self.governing(&request.session_id, &anchor, None) {
            Ok(policy) => policy,
            Err(_) => return EvidenceGrant::bounded(0),
        };
        if !governing.active() || governing.max_inline_bytes_per_round.is_none() {
            return EvidenceGrant::unbounded();
        }
        match self.access(&request.session_id, true, |state, _requested| {
            let turn_id = current_turn(state, &anchor, &governing);
            let turn = state.turns.get_mut(&turn_id).expect("current turn exists");
            let Some(epoch_id) = turn.epoch.as_ref().map(|epoch| epoch.id.clone()) else {
                return EvidenceGrant::unbounded();
            };
            let reserved = turn.epoch.as_ref().map(|epoch| epoch.inline_reserved).unwrap_or(0);
            // No research was admitted in this response: ordinary program output is untouched.
            if reserved == 0 {
                return EvidenceGrant::unbounded();
            }
            let direct_charged: u64 =
                turn.calls.values().filter(|record| record.epoch.as_str() == epoch_id.as_str()).map(|record| record.charged).sum();
            let published = turn.epoch.as_ref().map(|epoch| epoch.published).unwrap_or(0);
            let available = reserved.saturating_sub(direct_charged).saturating_sub(published);
            let granted = u64::try_from(request.inline_bytes).unwrap_or(u64::MAX).min(available);
            if let Some(epoch) = turn.epoch.as_mut() {
                epoch.published += granted;
            }
            EvidenceGrant::bounded(usize::try_from(granted).unwrap_or(usize::MAX))
        }) {
            Ok(grant) => grant,
            Err(_) => EvidenceGrant::bounded(0),
        }
    }

    /// The current turn's compact source manifest, for recovery after compaction.
    pub fn manifest(&self, session_id: &str) -> Option<ResearchManifest> {
        let anchor = anchor(&self.db, session_id).ok()?;
        let governing = self.governing(session_id, &anchor, None).ok()?;
        if !governing.active() {
            return None;
        }
        match self.access(session_id, false, |state, _requested| {
            let turn_id = current_turn(state, &anchor, &governing);
            let turn = state.turns.get(&turn_id)?;
            if turn.sources.is_empty() {
                return None;
            }
            Some(ResearchManifest { turn_id: turn.id.clone(), sources: turn.sources.clone(), omitted_bytes: turn.omitted_bytes })
        }) {
            Ok(value) => value,
            Err(_) => None,
        }
    }

    /// The current turn's manifest, filtered by the *current* webfetch rules: a stored handle is
    /// not authority after a policy change. Every stored redirect hop, the original URL and the
    /// final URL must be non-denied. The handle read itself re-asserts permission.
    pub fn manifest_for(&self, session_id: &str, rules: &[PermissionRule]) -> Option<ResearchManifest> {
        let mut manifest = self.manifest(session_id)?;
        manifest.retain_allowed(|source| {
            let allowed = |url: &str| crate::permission::evaluate("webfetch", url, rules).effect != Effect::Deny;
            allowed(&source.requested_url)
                && source.redirects.iter().all(|url| allowed(url))
                && source.final_url.as_deref().is_none_or(|url| allowed(url))
        });
        if manifest.sources.is_empty() {
            return None;
        }
        Some(manifest)
    }

    /// Whether this human turn has spent its feedback-round allowance: research tools are then
    /// hidden for later requests, while runtime rejection still applies. An unreadable journal
    /// hides them (fail closed).
    pub fn exhausted(&self, session_id: &str) -> bool {
        let anchor = match anchor(&self.db, session_id) {
            Ok(anchor) => anchor,
            Err(_) => return true,
        };
        let governing = match self.governing(session_id, &anchor, None) {
            Ok(policy) => policy,
            Err(_) => return true,
        };
        if !governing.active() {
            return false;
        }
        match self.access(session_id, false, |state, _requested| {
            let turn_id = current_turn(state, &anchor, &governing);
            let Some(turn) = state.turns.get(&turn_id) else { return false };
            turn.effective_policy(&governing).max_rounds_per_turn.is_some_and(|max| turn.rounds >= max)
        }) {
            Ok(value) => value,
            Err(_) => true,
        }
    }

    /// Aggregate counters of the current turn, for diagnostics and tests.
    pub fn turn_snapshot(&self, session_id: &str) -> TurnSnapshot {
        let anchor = match anchor(&self.db, session_id) {
            Ok(anchor) => anchor,
            Err(_) => return TurnSnapshot::default(),
        };
        let policy = self.governing(session_id, &anchor, None).unwrap_or_else(|_| self.policy_for(session_id));
        match self.access(session_id, false, |state, _| {
            let turn_id = current_turn(state, &anchor, &policy);
            let turn = state.turns.get(&turn_id).cloned().unwrap_or_default();
            TurnSnapshot {
                turn_id: turn.id,
                rounds: turn.rounds,
                provider_attempts: turn.attempts,
                inline_evidence_bytes: turn.inline_bytes,
                omitted_evidence_bytes: turn.omitted_bytes,
                envelope_bytes: turn.envelope_bytes,
                published_evidence_bytes: turn.epoch.as_ref().map(|epoch| epoch.published).unwrap_or(0),
                calls_proposed: turn.calls.len(),
                calls_admitted: turn.calls.values().filter(|c| c.disposition == Disposition::Admitted).count(),
                calls_deferred: turn.calls.values().filter(|c| c.disposition == Disposition::Deferred).count(),
                calls_running: turn.calls.values().filter(|c| c.disposition == Disposition::Running).count(),
                calls_settled: turn.calls.values().filter(|c| c.disposition == Disposition::Settled).count(),
                calls_interrupted: turn.calls.values().filter(|c| c.disposition == Disposition::Interrupted).count(),
                calls_local: turn.calls.values().filter(|c| c.local).count(),
                sources_recorded: turn.sources.len(),
            }
        }) {
            Ok(snapshot) => snapshot,
            Err(_) => TurnSnapshot::default(),
        }
    }
}

/// Charge the actual operation's ceiling when a before-hook retargeted an admitted call. Only the
/// call's own epoch can be checked exactly; a retarget after that response ended is refused.
fn charge_retarget(policy: &ResearchPolicy, turn: &mut TurnRecord, call: &ResearchCall, record: &CallRecord) -> bool {
    let policy = turn.effective_policy(policy);
    let policy = &policy;
    let same_epoch = turn.epoch.as_ref().is_some_and(|epoch| epoch.id == record.epoch);
    if !same_epoch {
        return false;
    }
    let epoch = turn.epoch.as_mut().expect("epoch exists");
    match call.operation {
        ResearchOperation::Search => match policy.max_searches_per_round {
            Some(max) if epoch.searches >= max => false,
            _ => {
                epoch.searches += 1;
                true
            }
        },
        ResearchOperation::Fetch => match policy.max_fetches_per_round {
            Some(max) if epoch.fetches >= max => false,
            _ => {
                epoch.fetches += 1;
                true
            }
        },
    }
}

/// A read-only view of the current turn's aggregate counters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TurnSnapshot {
    pub turn_id: String,
    pub rounds: u64,
    pub provider_attempts: u64,
    pub inline_evidence_bytes: u64,
    pub omitted_evidence_bytes: u64,
    pub envelope_bytes: u64,
    pub published_evidence_bytes: u64,
    pub calls_proposed: usize,
    pub calls_admitted: usize,
    pub calls_deferred: usize,
    pub calls_running: usize,
    pub calls_settled: usize,
    pub calls_interrupted: usize,
    pub calls_local: usize,
    pub sources_recorded: usize,
}

#[async_trait]
impl ResearchCallGate for ResearchControls {
    async fn admit(&self, call: ResearchCall) -> ResearchCallDecision {
        let anchor = match anchor(&self.db, &call.session_id) {
            Ok(anchor) => anchor,
            Err(error) => return ResearchCallDecision::deferred(ResearchLimit::JournalUnavailable, error),
        };
        let governing = match self.governing(&call.session_id, &anchor, Some(&call.call_id)) {
            Ok(policy) => policy,
            Err(error) => return ResearchCallDecision::deferred(ResearchLimit::JournalUnavailable, error),
        };
        if !governing.active() {
            return ResearchCallDecision::Admitted;
        }
        match self.access(&call.session_id, true, |state, _requested| {
            let turn_id = current_turn(state, &anchor, &governing);
            let turn = state.turns.get_mut(&turn_id).expect("current turn exists");
            match admit_round(&governing, turn, &call) {
                Ok(_) => ResearchCallDecision::Admitted,
                Err((limit, detail)) => ResearchCallDecision::Deferred { limit, detail },
            }
        }) {
            Ok(decision) => decision,
            Err(error) => ResearchCallDecision::deferred(ResearchLimit::JournalUnavailable, error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_resolves_the_additive_config() {
        let config = rally_config::schema::Research {
            enabled: Some(true),
            max_searches_per_round: Some(8),
            fallback: Some(rally_config::schema::ResearchFallback {
                enabled: Some(true),
                max_attempts: Some(3),
                providers: Some(vec!["exa".into()]),
            }),
            ..Default::default()
        };
        let policy = ResearchPolicy::from_config(Some(&config));
        assert!(policy.active());
        assert_eq!(policy.max_searches_per_round, Some(8));
        assert!(policy.fallback_enabled);
        assert_eq!(policy.fallback_max_attempts, Some(3));
        assert_eq!(policy.fallback_providers, vec!["exa".to_string()]);
        assert!(!ResearchPolicy::from_config(None).active());
        // Fallback defaults on with no config, no fallback block, or no
        // explicit enabled flag; only an explicit false disables it. The
        // runner overwrites the service policy from this every turn, so the
        // default here is what keeps keyless search falling back.
        assert!(ResearchPolicy::default().fallback_enabled);
        assert!(ResearchPolicy::from_config(None).fallback_enabled);
        let no_fallback = rally_config::schema::Research { enabled: Some(true), ..Default::default() };
        assert!(ResearchPolicy::from_config(Some(&no_fallback)).fallback_enabled);
        let unset = rally_config::schema::Research {
            fallback: Some(rally_config::schema::ResearchFallback { enabled: None, max_attempts: None, providers: None }),
            ..Default::default()
        };
        assert!(ResearchPolicy::from_config(Some(&unset)).fallback_enabled);
        let disabled = rally_config::schema::Research {
            fallback: Some(rally_config::schema::ResearchFallback {
                enabled: Some(false),
                max_attempts: None,
                providers: None,
            }),
            ..Default::default()
        };
        assert!(!ResearchPolicy::from_config(Some(&disabled)).fallback_enabled);
    }

    #[test]
    fn inline_share_is_fixed_by_call_cap() {
        let mut policy = ResearchPolicy { enabled: true, max_inline_bytes_per_round: Some(96 * 1024), ..ResearchPolicy::default() };
        policy.max_searches_per_round = Some(8);
        policy.max_fetches_per_round = Some(4);
        assert_eq!(inline_share(&policy), (96 * 1024) / 12);
        policy.max_inline_bytes_per_round = None;
        assert_eq!(inline_share(&policy), u64::MAX);
    }

    #[test]
    fn epoch_reservation_bounds_any_partial_config() {
        // No call cap: each call reserves half of what remains, so unlimited calls cannot
        // exceed B in total while later calls still get a share.
        let policy = ResearchPolicy { enabled: true, max_inline_bytes_per_round: Some(100), ..ResearchPolicy::default() };
        let mut epoch = EpochRecord::default();
        assert_eq!(reserve_inline(&policy, &mut epoch), 50);
        assert_eq!(reserve_inline(&policy, &mut epoch), 25);
        let total: u64 = 50 + 25 + (0..100).map(|_| reserve_inline(&policy, &mut epoch)).sum::<u64>();
        assert!(total <= 100, "reservations exceeded B: {total}");
        // Partial cap: every reservation comes out of the same remaining budget.
        let policy = ResearchPolicy {
            enabled: true,
            max_inline_bytes_per_round: Some(100),
            max_searches_per_round: Some(2),
            ..ResearchPolicy::default()
        };
        let mut epoch = EpochRecord::default();
        let total: u64 = (0..100).map(|_| reserve_inline(&policy, &mut epoch)).sum();
        assert_eq!(total, 100);
    }

    #[test]
    fn round_admission_is_ordered_and_idempotent() {
        let policy = ResearchPolicy {
            enabled: true,
            max_searches_per_round: Some(1),
            max_rounds_per_turn: Some(1),
            ..ResearchPolicy::default()
        };
        let mut turn = TurnRecord { anchor: "u1".into(), ..TurnRecord::default() };
        let call = |id: &str, message: &str| ResearchCall {
            session_id: "s".into(),
            message_id: message.into(),
            call_id: id.into(),
            operation: ResearchOperation::Search,
        };
        assert!(admit_round(&policy, &mut turn, &call("c1", "m1")).is_ok());
        // Same ID: no second debit.
        assert!(admit_round(&policy, &mut turn, &call("c1", "m1")).is_ok());
        assert_eq!(turn.rounds, 1);
        // Second call in the same response: per-round search cap.
        assert!(matches!(admit_round(&policy, &mut turn, &call("c2", "m1")), Err((ResearchLimit::RoundSearches, _))));
        // A retry with a fresh assistant message cannot reset the turn's round cap.
        assert!(matches!(admit_round(&policy, &mut turn, &call("c3", "m2")), Err((ResearchLimit::TurnRounds, _))));
        assert_eq!(turn.rounds, 1);
    }

    #[test]
    fn deferred_calls_report_their_original_limit() {
        let policy = ResearchPolicy { enabled: true, max_fetches_per_round: Some(0), ..ResearchPolicy::default() };
        let mut turn = TurnRecord { anchor: "u1".into(), ..TurnRecord::default() };
        let call = ResearchCall {
            session_id: "s".into(),
            message_id: "m1".into(),
            call_id: "c1".into(),
            operation: ResearchOperation::Fetch,
        };
        assert!(matches!(admit_round(&policy, &mut turn, &call), Err((ResearchLimit::RoundFetches, _))));
        assert!(matches!(admit_round(&policy, &mut turn, &call), Err((ResearchLimit::RoundFetches, _))));
    }
}
