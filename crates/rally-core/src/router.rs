//! Provider failover router: candidates, ranking, and switching.
//!
//! When a step fails for a configured reason (a rate limit, an exhausted account, a bad key, an
//! overloaded provider, …), the router advances to the next candidate and the runner re-runs the step
//! with that model/credential, continuing the turn. It is **on by default**: an absent `router` block
//! in `<config>/cli.json` arms every switchable reason, and the policy tier alone can pick a
//! candidate — so a setup with many providers and no hand-written `chain` fails over out of the box.
//! `"enabled": false` (or an empty `on`) is the explicit opt-out.
//!
//! Two ways to pick the next model:
//!
//! * **Configured chain** — a hand-written list (`provider/model`, `provider/label/model`, with `*`
//!   wildcards for the account and/or the model). A chain is an instruction, not a hint: its entries
//!   are considered first, in declared order.
//! * **Ranking** ([`Arena::rank`]) — when the router is given an [`Arena`] (the catalog, every stored
//!   credential and the [`crate::health`] registry) it also knows the other *configured*
//!   candidates: the same model on another configured provider, the same model on another account,
//!   the cheapest configured model. A catalog entry the user never configured (no credential, not
//!   enabled in config, never seen working) is never a failover target: sweeping unconfigured
//!   free catalog models after a quota failure hangs the turn on models nobody chose. It sorts
//!   candidates by the configured [`Policy`] and puts the accounts that are available right now
//!   ahead of ones that are cooling down.
//!
//! [`Router::preflight`] uses the same knowledge *before* a request is sent, so a turn that would
//! start on a model the health registry already knows is cooling down moves first instead of paying
//! for the failure.
//!
//! The error taxonomy is the one already computed by `rally-ai` (`ErrorKind`) and `errors::from_ai`
//! (`SessionError.kind`); this module only maps it to the small set of reasons the router switches on.

use std::collections::HashSet;

use rally_ai::catalog::{Catalog, ModelInfo};
use rally_ai::credentials::{Credential, CredentialStore};
use rally_schema::event::SessionEvent;
use rally_schema::types::{Metadata, ModelRef, SessionError};
use serde_json::{Map, Value};

use crate::bus::Bus;
use crate::health;

/// Why a step failed, as far as the router is concerned. `Other` is never switchable: a malformed
/// request or a tool error must not hop providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reason {
    RateLimit,
    Auth,
    Overloaded,
    Unreachable,
    Timeout,
    Other,
}

impl Reason {
    pub fn as_str(&self) -> &'static str {
        match self {
            Reason::RateLimit => "rate_limit",
            Reason::Auth => "auth",
            Reason::Overloaded => "overloaded",
            Reason::Unreachable => "unreachable",
            Reason::Timeout => "timeout",
            Reason::Other => "other",
        }
    }

    fn switchable(&self) -> bool {
        !matches!(self, Reason::Other)
    }
}

impl std::str::FromStr for Reason {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // `quota` is accepted as an alias for `rate_limit`: rally-ai classifies both quota-exceeded
        // and plain 429 failures as rate limits (see `classify` below).
        Ok(match s {
            "rate_limit" | "ratelimit" | "quota" => Reason::RateLimit,
            "auth" | "authentication" => Reason::Auth,
            "overloaded" | "overload" | "internal" => Reason::Overloaded,
            "unreachable" | "network" | "transport" => Reason::Unreachable,
            "timeout" => Reason::Timeout,
            _ => return Err(()),
        })
    }
}

/// Classify the underlying provider error. `ErrorKind` is the canonical classification produced by
/// rally-ai (HTTP status/body → kind), so this is a thin mapping, not a second classifier.
pub fn classify(error: &rally_ai::AIError) -> Reason {
    use rally_ai::ErrorKind;
    match &error.kind {
        // 429s and quota/budget/usage-limit errors are all "this account can't take more requests".
        ErrorKind::RateLimit { .. } | ErrorKind::QuotaExceeded { .. } => Reason::RateLimit,
        ErrorKind::Authentication => Reason::Auth,
        ErrorKind::ProviderInternal { .. } => Reason::Overloaded,
        ErrorKind::Timeout { .. } => Reason::Timeout,
        ErrorKind::Transport { code: Some(code), .. } if code == "Timeout" => Reason::Timeout,
        ErrorKind::Transport { .. } | ErrorKind::NoRoute { .. } => Reason::Unreachable,
        _ => Reason::Other,
    }
}

/// Classify the `SessionError` the runner holds after a step. `errors::from_ai` has already mapped
/// the `AIError` into these `provider.*` kind strings, so this mirrors that mapping; the two
/// classifiers are kept in agreement by a unit test.
pub fn classify_session(error: &SessionError) -> Reason {
    match error.kind.as_str() {
        "provider.rate-limit"
        | "provider.quota"
        | "provider.free-limit"
        | "provider.go-limit"
        | "provider.budget-limit"
        | "provider.model-budget-limit"
        | "provider.chatgpt-limit" => Reason::RateLimit,
        "provider.auth" => Reason::Auth,
        "provider.internal" => Reason::Overloaded,
        "provider.timeout" => Reason::Timeout,
        "provider.transport" | "provider.no-route" => Reason::Unreachable,
        _ => Reason::Other,
    }
}

/// One *concrete* chain entry: `provider/model` or `provider/label/model`, where `label` names a
/// credential. This is the type the rest of the system works with; wildcards are decoded into a
/// [`ChainEntry`] and expanded through an [`Arena`] into these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub provider_id: String,
    pub credential_label: Option<String>,
    pub model_id: String,
}

impl Target {
    pub fn parse(entry: &str) -> Option<Target> {
        let parts: Vec<&str> = entry.split('/').filter(|p| !p.is_empty()).collect();
        match parts.as_slice() {
            [provider, model] => Some(Target { provider_id: (*provider).into(), credential_label: None, model_id: (*model).into() }),
            [provider, label, model] => Some(Target {
                provider_id: (*provider).into(),
                credential_label: Some((*label).into()),
                model_id: (*model).into(),
            }),
            _ => None,
        }
    }

    pub fn model_ref(&self) -> ModelRef {
        ModelRef { provider_id: self.provider_id.clone(), id: self.model_id.clone(), variant: None }
    }

    /// How a target is named in logs and diagnostic messages.
    pub fn display(&self) -> String {
        match &self.credential_label {
            Some(label) => format!("{}/{} / {}", self.provider_id, label, self.model_id),
            None => format!("{}/{}", self.provider_id, self.model_id),
        }
    }

    fn key(&self) -> (String, String, Option<String>) {
        (self.provider_id.clone(), self.model_id.clone(), self.credential_label.clone())
    }
}

/// The registry identity of a target: provider, account label (when one is addressed) and model.
pub fn key_of(target: &Target) -> health::Key {
    health::Key::new(target.provider_id.clone(), target.credential_label.clone(), target.model_id.clone())
}

/// How the policy tier orders the candidates the user did not name explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Policy {
    /// The same model id on every other provider first (a like-for-like swap), then everything else in
    /// catalog order (newest release first).
    #[default]
    SameModelFirst,
    /// Known-zero-cost models only; unknown pricing is not free and paid models are excluded.
    FreeFirst,
    /// Ascending by `(input + output)` USD per million tokens, ties broken by newest release.
    Cheapest,
}

impl Policy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Policy::SameModelFirst => "same_model_first",
            Policy::FreeFirst => "free_first",
            Policy::Cheapest => "cheapest",
        }
    }
}

impl std::str::FromStr for Policy {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        // Exact strings only: `cli.json` is validated against the same list, so an alias here would
        // accept a value the schema rejects and hide the typo.
        Ok(match s {
            "same_model_first" => Policy::SameModelFirst,
            "free_first" => Policy::FreeFirst,
            "cheapest" => Policy::Cheapest,
            _ => return Err(()),
        })
    }
}

/// One chain entry as written by the user, wildcards included.
///
/// `*` in the account position means "every credential label of this integration"; `*` in the model
/// position means "this provider's best model under the [`Policy`]". Both are expanded by
/// [`Arena::rank`], which is the only place that can do it: expansion needs the credential store and
/// the catalog. A plain entry is resolved by [`ChainEntry::fixed`] without any I/O, which is what the
/// arena-less [`Router::on_failure`] uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainEntry {
    pub provider_id: String,
    /// `None` = any/active account (the provider's selected credential).
    pub account: Option<String>,
    pub account_wildcard: bool,
    pub model: String,
    pub model_wildcard: bool,
}

impl ChainEntry {
    /// `provider/model`, `provider/*`, `provider/label/model` or `provider/*/*`. Exactly the two
    /// shapes [`Target::parse`] accepts, plus `*` placeholders.
    pub fn parse(entry: &str) -> Option<ChainEntry> {
        let parts: Vec<&str> = entry.split('/').filter(|p| !p.is_empty()).collect();
        match parts.as_slice() {
            [provider, model] => Some(ChainEntry {
                provider_id: (*provider).into(),
                account: None,
                account_wildcard: false,
                model: (*model).into(),
                model_wildcard: *model == "*",
            }),
            [provider, label, model] => Some(ChainEntry {
                provider_id: (*provider).into(),
                account: (*label != "*").then(|| (*label).to_string()),
                account_wildcard: *label == "*",
                model: (*model).into(),
                model_wildcard: *model == "*",
            }),
            _ => None,
        }
    }

    /// The concrete target when neither field is a wildcard. Delegates to [`Target::parse`] so the
    /// two decoders cannot drift.
    pub fn fixed(&self) -> Option<Target> {
        if self.model_wildcard || self.account_wildcard {
            return None;
        }
        let text = match &self.account {
            Some(account) => format!("{}/{}/{}", self.provider_id, account, self.model),
            None => format!("{}/{}", self.provider_id, self.model),
        };
        Target::parse(&text)
    }
}

/// The decoded `router` object of `<config>/cli.json`.
#[derive(Debug, Clone)]
pub struct Config {
    pub enabled: bool,
    pub chain: Vec<ChainEntry>,
    pub on: Vec<Reason>,
    /// How the policy tier orders candidates the chain did not name.
    pub policy: Policy,
    /// Emit the current model on the provider's other credential labels even with no chain.
    pub rotate_accounts: bool,
    /// A non-empty chain is the complete approved fallback boundary by default. Set false only to
    /// explicitly allow rotation/policy candidates after the chain.
    pub exclusive_chain: bool,
    /// Optional provider/integration allowlist. Empty means no additional provider restriction;
    /// a non-empty chain is still exclusive unless `exclusive_chain` is false.
    pub allowed_providers: Vec<String>,
    /// Only models with complete, known zero pricing may be selected as fallbacks.
    pub free_only: bool,
    /// Optional hard cap on known input+output USD per million tokens. Unknown pricing is rejected
    /// whenever a cap is set.
    pub max_cost_per_million: Option<f64>,
    /// Queue and auto-continue after a legitimate quota/free-limit reset when no approved
    /// fallback is currently available.
    pub wait_for_reset: bool,
    /// Maximum reset wait. Longer provider resets fail honestly instead of parking forever.
    pub max_wait_ms: f64,
    /// Spread a chat across an integration's credentials by quota and free slots, and keep each key
    /// inside its concurrent-request allowance. Independent of `enabled`: it is its own switch, and
    /// it works whether or not the reactive failover router is armed.
    pub account_scheduler: bool,
    /// Integration defaults and optional `integration/label` overrides. Local process limits,
    /// not claims about provider quota or whether keys belong to independent upstream accounts.
    pub account_limits: std::collections::HashMap<String, crate::scheduler::AccountLimits>,
    /// Base cooldown for a failed candidate, doubled per consecutive failure.
    pub cooldown_ms: f64,
    /// Upper bound for that exponential backoff.
    pub max_cooldown_ms: f64,
    /// A `policy` value that could not be decoded. `decode` drops the whole file for an invalid
    /// `policy` (so this is only reachable through `RALLY_CLI_CONFIG_CONTENT` or a future lenient
    /// decode), but the decoder must never silently accept a typo, so the failure is kept here for
    /// the caller to surface as a transcript warning instead of being lost.
    pub policy_error: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            // On by default: no `cli.json` edit is needed to get failover. The policy tier is the
            // source of candidates (`chain` stays empty, `rotate_accounts` stays off), which is what
            // a user with many one-key providers and no hand-written chain wants.
            enabled: DEFAULT_ENABLED,
            chain: Vec::new(),
            on: DEFAULT_ON.to_vec(),
            policy: Policy::default(),
            rotate_accounts: false,
            exclusive_chain: true,
            allowed_providers: Vec::new(),
            free_only: false,
            max_cost_per_million: None,
            wait_for_reset: true,
            max_wait_ms: DEFAULT_MAX_WAIT_MS,
            account_scheduler: false,
            account_limits: Default::default(),
            cooldown_ms: DEFAULT_COOLDOWN_MS,
            max_cooldown_ms: DEFAULT_MAX_COOLDOWN_MS,
            policy_error: None,
        }
    }
}

/// Whether the router is armed when `enabled` is not written.
///
/// On: failover needs no `cli.json` edit. The policy tier supplies the candidates (`chain` stays
/// empty, `rotate_accounts` stays off), which is what a user with many one-key providers and no
/// hand-written chain wants. `"enabled": false` is the explicit opt-out.
pub const DEFAULT_ENABLED: bool = true;

/// Cooldown of a first failure, in milliseconds.
pub const DEFAULT_COOLDOWN_MS: f64 = 60_000.0;
/// Cap of the exponential cooldown, in milliseconds.
pub const DEFAULT_MAX_COOLDOWN_MS: f64 = 900_000.0;
/// Default maximum legitimate reset wait (15 minutes). A longer provider reset (the anonymous
/// free tier declares ~62 minutes) fails honestly with its retry time instead of parking a
/// turn — silently in `rally run` — for an hour. Raise `router.max_wait_ms` to queue longer.
pub const DEFAULT_MAX_WAIT_MS: f64 = 900_000.0;

/// Most policy-tier candidates one turn will walk. A generic quota/rate failure must not sweep
/// the whole catalog model by model; the explicit chain is the user's instruction and is not capped.
pub const MAX_POLICY_CANDIDATES: usize = 4;

/// Every reason the router switches on when `on` is not written: the provider-availability signals.
/// `Other` is deliberately absent — a malformed request must never hop providers.
pub const DEFAULT_ON: [Reason; 5] =
    [Reason::RateLimit, Reason::Auth, Reason::Overloaded, Reason::Unreachable, Reason::Timeout];

impl Config {
    /// Decode the `router` sub-object of a decoded `cli.json`. An absent or unreadable block yields
    /// the always-on default; only an explicit `enabled: false` (or an empty `on`) disables it.
    pub fn from_value(value: Option<&Value>) -> Config {
        let Some(object) = value.and_then(Value::as_object) else {
            return if value.is_none() { Config::default() } else { Self::invalid("router must be an object") };
        };
        const KEYS: &[&str] = &["enabled","chain","on","policy","rotate_accounts","exclusive_chain","allowed_providers","free_only","max_cost_per_million","wait_for_reset","max_wait_ms","account_scheduler","account_limits","cooldown_ms","max_cooldown_ms"];
        if let Some(key) = object.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Self::invalid(&format!("unknown router key `{key}`"));
        }
        let bool_key = |name: &str| object.get(name).is_none_or(Value::is_boolean);
        if !["enabled","rotate_accounts","exclusive_chain","free_only","wait_for_reset","account_scheduler"].iter().all(|k| bool_key(k)) {
            return Self::invalid("router boolean keys must be true or false");
        }
        if object.get("chain").is_some_and(|v| v.as_array().is_none_or(|a| a.iter().any(|e| e.as_str().and_then(ChainEntry::parse).is_none()))) {
            return Self::invalid("router chain entries must be provider/model or provider/account/model");
        }
        if object.get("on").is_some_and(|v| v.as_array().is_none_or(|a| a.iter().any(|e| e.as_str().is_none_or(|s| s.parse::<Reason>().is_err())))) {
            return Self::invalid("router `on` contains an unknown reason");
        }
        if object.get("allowed_providers").is_some_and(|v| v.as_array().is_none_or(|a| a.iter().any(|e| e.as_str().is_none_or(|s| s.is_empty())))) {
            return Self::invalid("router allowed_providers must be non-empty provider names");
        }
        for key in ["max_cost_per_million","max_wait_ms","cooldown_ms","max_cooldown_ms"] {
            if object.get(key).is_some_and(|v| milliseconds(Some(v)).is_none()) {
                return Self::invalid(&format!("router `{key}` must be a finite non-negative number"));
            }
        }
        let enabled = object.get("enabled").and_then(Value::as_bool).unwrap_or(DEFAULT_ENABLED);
        let chain = object
            .get("chain")
            .and_then(Value::as_array)
            .map(|entries| entries.iter().filter_map(|v| v.as_str().and_then(ChainEntry::parse)).collect())
            .unwrap_or_default();
        let on = match object.get("on").and_then(Value::as_array) {
            Some(values) => values.iter().filter_map(|v| v.as_str().and_then(|s| s.parse().ok())).collect(),
            None => DEFAULT_ON.to_vec(),
        };
        let (policy, policy_error) = decode_policy(object.get("policy"));
        let rotate_accounts = object.get("rotate_accounts").and_then(Value::as_bool).unwrap_or(false);
        let exclusive_chain = object.get("exclusive_chain").and_then(Value::as_bool).unwrap_or(true);
        let allowed_providers = object.get("allowed_providers").and_then(Value::as_array)
            .map(|values| values.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let free_only = object.get("free_only").and_then(Value::as_bool).unwrap_or(false);
        let max_cost_per_million = milliseconds(object.get("max_cost_per_million"));
        let wait_for_reset = object.get("wait_for_reset").and_then(Value::as_bool).unwrap_or(true);
        let max_wait_ms = milliseconds(object.get("max_wait_ms")).unwrap_or(DEFAULT_MAX_WAIT_MS);
        let account_scheduler = object.get("account_scheduler").and_then(Value::as_bool).unwrap_or(false);
        let account_limits = object.get("account_limits").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        let cooldown_ms = milliseconds(object.get("cooldown_ms")).unwrap_or(DEFAULT_COOLDOWN_MS);
        let max_cooldown_ms = milliseconds(object.get("max_cooldown_ms")).unwrap_or(DEFAULT_MAX_COOLDOWN_MS);
        if let Some(error) = policy_error {
            return Self::invalid(&error);
        }
        Config { enabled, chain, on, policy, rotate_accounts, exclusive_chain, allowed_providers, free_only, max_cost_per_million, wait_for_reset, max_wait_ms, account_scheduler, account_limits, cooldown_ms, max_cooldown_ms, policy_error: None }
    }

    /// Invalid boundary config fails closed: no failover, rotation, scheduler, or reset wait
    /// can spend outside an intended boundary because of a typo.
    fn invalid(message: &str) -> Config {
        Config { enabled: false, on: Vec::new(), rotate_accounts: false, wait_for_reset: false, account_scheduler: false, policy_error: Some(message.to_string()), ..Config::default() }
    }

    /// Load `router` from the global `cli.json` (and `RALLY_CLI_CONFIG_CONTENT`).
    pub fn load(global: &rally_util::Global) -> Config {
        let file = global.config.join("cli.json");
        let mut raw = std::fs::read_to_string(&file).ok().and_then(|t| rally_config::cli::migrate::parse_jsonc(&t));
        if let Some(extra) = rally_util::variable::env_var("CLI_CONFIG_CONTENT")
            .and_then(|s| rally_config::cli::migrate::parse_jsonc(&s))
        {
            raw = Some(match raw {
                Some(base) => Value::Object(rally_config::cli::config::merge_records(
                    base.as_object().unwrap_or(&Map::new()),
                    extra.as_object().unwrap_or(&Map::new()),
                )),
                None => extra,
            });
        }
        if let Some(router) = raw.as_ref().and_then(|r| r.get("router")) {
            let checked = Config::from_value(Some(router));
            if checked.policy_error.is_some() {
                return checked;
            }
        }
        let decoded = raw.as_ref().and_then(rally_config::cli::schema::decode);
        match (raw.as_ref().and_then(|r| r.get("router")), decoded.as_ref().and_then(|d| d.get("router"))) {
            (Some(_), None) => Config::invalid("router config is invalid; failover disabled until fixed"),
            (_, router) => Config::from_value(router),
        }
    }

    /// Whether the router can do anything at all: enabled and triggered by at least one reason.
    ///
    /// There is deliberately no "has candidates" clause. The policy tier ranks every available model
    /// across the catalog, so an active router with no `chain` and no `rotate_accounts` still has
    /// somewhere to go — that is the default. A router with nothing new to try does not invent a
    /// failure: [`Router::on_failure_with`] returns [`Switch::No`] there, preserving the original
    /// error.
    pub fn is_active(&self) -> bool {
        self.enabled && !self.on.is_empty()
    }

    pub fn triggers(&self, reason: Reason) -> bool {
        self.is_active() && reason.switchable() && self.on.contains(&reason)
    }
}

/// `policy` decoding: absent is the default, a recognised string is the policy, everything else keeps
/// the default **and** reports why.
fn decode_policy(value: Option<&Value>) -> (Policy, Option<String>) {
    match value {
        None | Some(Value::Null) => (Policy::default(), None),
        Some(Value::String(text)) => match text.parse::<Policy>() {
            Ok(policy) => (policy, None),
            Err(()) => (
                Policy::default(),
                Some(format!(
                    "unknown router policy `{text}` (expected one of same_model_first, free_first, cheapest)"
                )),
            ),
        },
        Some(other) => (Policy::default(), Some(format!("router policy must be a string, got {other}"))),
    }
}

/// A non-negative, finite millisecond value.
fn milliseconds(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|ms| ms.is_finite() && *ms >= 0.0)
}

/// The runner's next action after the router has handled a failure.
pub enum SwitchPlan {
    /// Not a configured reason: keep today's retry / failure behaviour.
    NotHandled,
    /// Continue the loop on the new model.
    Switched,
    /// Fail with the original error, annotated with the exhausted chain.
    Exhausted(SessionError),
    /// No approved candidate is available now; queue until the legitimate reset, then continue
    /// the same step once. The runner owns cancellation and the visible retry event.
    Wait { delay_ms: u64, error: SessionError },
}

/// What a failure means for the router.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Switch {
    /// Not a configured reason, this reason already failed here, or there was nothing new to try:
    /// use the normal retry path and keep the original error.
    No,
    /// Advance to this target and re-run the step.
    To(Target),
    /// Every candidate has been tried: fail with the original error plus a note.
    Exhausted,
}

/// Turn-scoped router state. Created once per drain, so no candidate is used twice in a turn.
pub struct Router {
    config: Config,
    /// The model currently in effect (`None` = the user's explicit model). Set on the first step and
    /// updated on each switch; applied to every step's context load so the whole turn stays on it.
    model: Option<ModelRef>,
    /// Targets already used, including the user's original model. Keys are (provider, model, label).
    tried: HashSet<(String, String, Option<String>)>,
    /// Reasons already handled for the current target, to ignore duplicate failure events.
    failed_here: HashSet<Reason>,
    /// The account label the current model is running as, when known.
    current_account: Option<String>,
    waited_ms: f64,
}

impl Router {
    pub fn new(config: Config) -> Router {
        Router { config, model: None, tried: HashSet::new(), failed_here: HashSet::new(), current_account: None, waited_ms: 0.0 }
    }

    pub fn is_active(&self) -> bool {
        self.config.is_active()
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The effective model override, if the router has switched (or is configured to apply one).
    #[must_use]
    pub fn model(&self) -> Option<&ModelRef> {
        self.config.is_active().then_some(self.model.as_ref()).flatten()
    }

    /// The account label the current model is running as, when the router knows it. Used to key the
    /// health registry: `100milionseek/personal` and `100milionseek/work` fail independently.
    pub fn current_account(&self) -> Option<&str> {
        self.current_account.as_deref()
    }

    /// Whether the quota-aware account scheduler is armed (`router.account_scheduler`).
    ///
    /// Deliberately not part of [`Config::is_active`]: the scheduler is a pre-emptive mechanism that
    /// works without the reactive failover router, and turning failover off must not disable it.
    pub fn account_scheduler(&self) -> bool {
        self.config.account_scheduler
    }

    /// Record the turn's starting model. No-op once a switch has happened or when disabled.
    pub fn set_model(&mut self, model: ModelRef) {
        if self.config.is_active() && self.model.is_none() {
            self.tried.insert((model.provider_id.clone(), model.id.clone(), None));
            self.model = Some(model);
        }
    }

    /// Record which account label the model in effect is running as, so a failure is charged to the
    /// right credential. Called from the runner once the request's credential is known.
    pub fn set_account(&mut self, account: Option<&str>) {
        self.current_account = account.map(str::to_string);
    }

    /// After a reset wait, candidates may be tried again in the same turn. This is only called
    /// after the provider-declared reset/cooldown has elapsed, never to bypass a limit.
    /// Reserve part of the total reset-wait budget for this turn.
    pub fn reserve_wait(&mut self, delay_ms: f64) -> bool {
        if !delay_ms.is_finite() || delay_ms <= 0.0 || self.waited_ms + delay_ms > self.config.max_wait_ms {
            return false;
        }
        self.waited_ms += delay_ms;
        true
    }

    pub fn wait_budget_remaining_ms(&self) -> f64 {
        (self.config.max_wait_ms - self.waited_ms).max(0.0)
    }

    pub fn reset_after_wait(&mut self, current: &ModelRef) {
        self.reset_after_wait_with(current, |_| true);
    }

    /// After a reset wait, only candidates whose reset elapsed may be retried; auth-failed or
    /// still-cooling candidates stay tried. `available` receives (provider, model, account).
    pub fn reset_after_wait_with(&mut self, current: &ModelRef, available: impl Fn(&(String, String, Option<String>)) -> bool) {
        self.tried.retain(|key| !available(key));
        self.failed_here.clear();
        self.model = Some(current.clone());
        self.tried.insert((current.provider_id.clone(), current.id.clone(), None));
    }

    /// Decide what a failure of `reason` means, without an [`Arena`]: walk the hand-written chain, in
    /// declared order. Wildcard entries cannot be expanded without the catalog, so they are skipped
    /// here — the runner should call [`Router::on_failure_with`].
    pub fn on_failure(&mut self, reason: Reason) -> Switch {
        self.on_failure_with_health(reason, &health::Health::default(), 0.0)
    }

    pub fn on_failure_with_health(&mut self, reason: Reason, health: &health::Health, now_ms: f64) -> Switch {
        self.on_failure_with_health_scoped(reason, health, now_ms, true, None)
    }

    /// [`Router::on_failure_with_health`] with the provider-wide guard: when the failure
    /// pools across the integration, chain entries on the current provider are skipped
    /// even without a catalog to rank candidates.
    pub fn on_failure_with_health_scoped(&mut self, reason: Reason, health: &health::Health, now_ms: f64, credential_scoped: bool, current_provider: Option<&str>) -> Switch {
        if !self.config.triggers(reason) || !self.failed_here.insert(reason) {
            return Switch::No;
        }
        // Without a catalog, pricing cannot be verified: a pricing boundary fails closed.
        if self.config.free_only || self.config.policy == Policy::FreeFirst || self.config.max_cost_per_million.is_some() {
            return Switch::No;
        }
        let mut walked = false;
        for entry in &self.config.chain {
            let Some(target) = entry.fixed() else { continue };
            if !target_allowed(&self.config, &target.provider_id, None) { continue; }
            if !credential_scoped && current_provider == Some(target.provider_id.as_str()) { continue; }
            if reason == Reason::RateLimit && self.config.wait_for_reset && !health.available(&key_of(&target), now_ms) { continue; }
            walked = true;
            if self.tried.insert(target.key()) {
                self.model = Some(target.model_ref());
                self.failed_here.clear();
                return Switch::To(target);
            }
        }
        // With no concrete entry there is nothing this API can expand (rotation and the policy tier
        // need the catalog). `NotHandled` keeps today's retry path instead of claiming exhaustion.
        if !walked {
            return Switch::No;
        }
        Switch::Exhausted
    }

    /// Decide what a failure of `reason` means with the full picture: walk the ranked candidates
    /// (chain → account rotation → policy), each at most once per turn.
    ///
    /// The router is on by default, so an empty candidate list is the normal case with a one-model
    /// catalog — and it must not be reported as exhaustion. `tried` holds the user's own starting
    /// model (see [`Router::set_model`]), so `tried.len() > 1` is precisely "at least one candidate
    /// was actually walked". Below that, `Switch::No` keeps the ordinary retry/failure path and the
    /// original error message intact — the same discipline [`Router::on_failure`] applies with its
    /// `walked` flag.
    pub fn on_failure_with(&mut self, reason: Reason, arena: &Arena<'_>) -> Switch {
        self.on_failure_scoped(reason, arena, true)
    }

    /// A provider-wide failure cannot be recovered by another credential/model on that integration.
    pub fn on_failure_scoped(&mut self, reason: Reason, arena: &Arena<'_>, credential_scoped: bool) -> Switch {
        if !self.config.triggers(reason) || !self.failed_here.insert(reason) {
            return Switch::No;
        }
        let current = self.effective_current();
        for target in arena.rank(&current, &self.config) {
            if reason == Reason::RateLimit && self.config.wait_for_reset && !arena.health.available(&key_of(&target), arena.now_ms) {
                continue;
            }
            if !credential_scoped && arena.catalog.integration_id(&target.provider_id) == arena.catalog.integration_id(&current.provider_id) {
                continue;
            }
            if self.tried.insert(target.key()) {
                self.current_account = target.credential_label.clone();
                self.model = Some(target.model_ref());
                self.failed_here.clear();
                return Switch::To(target);
            }
        }
        if self.tried.len() > 1 {
            Switch::Exhausted
        } else {
            Switch::No
        }
    }

    /// Turn start: when the current model is unavailable, return the best available candidate.
    /// `None` means "keep the current model". Must not switch when the model is available.
    ///
    /// `current` seeds the turn the first time; once the router has switched, the model it switched
    /// to is what will actually be sent, so that is the one checked on a later call.
    #[must_use]
    pub fn preflight(&mut self, current: &ModelRef, arena: &Arena<'_>) -> Option<Target> {
        if !self.config.is_active() {
            return None;
        }
        self.set_model(current.clone());
        let current = self.effective_current();
        if self.config.account_scheduler && arena.current_account.is_none() && arena.selected_label(&current.provider_id).is_some() {
            // Let admission assign a fresh session first. Cooling the interactive default is not
            // evidence that the model (or this new session) is unavailable.
            return None;
        }
        let account = arena.current_account.map(str::to_string).or_else(|| arena.selected_label(&current.provider_id));
        // Remember it, so a failure of this very model is charged to the same registry key the check
        // just used — a mismatch would make the cooldown invisible to the next turn.
        // The scheduler has not assigned a fresh session yet. The global default may be checked
        // for model health, but must not become a sticky session assignment by side effect.
        if !self.config.account_scheduler || arena.current_account.is_some() {
            self.current_account = account.clone();
        }
        let key = health::Key::new(current.provider_id.clone(), account, current.id.clone());
        if arena.health.available(&key, arena.now_ms) {
            return None;
        }
        // A provider-wide limit on the current model pools across the integration (see
        // `credential_scoped`): preflight must not sweep same-provider models either.
        let provider_wide = arena.health.get(&key).is_some_and(|record| {
            matches!(record.kind.as_str(), "provider.free-limit" | "provider.budget-limit")
        });
        for target in arena.rank(&current, &self.config) {
            if self.config.wait_for_reset && !arena.health.available(&key_of(&target), arena.now_ms) {
                continue;
            }
            if provider_wide
                && arena.catalog.integration_id(&target.provider_id) == arena.catalog.integration_id(&current.provider_id)
            {
                continue;
            }
            if self.tried.insert(target.key()) {
                // Keep the account in step with the model, exactly as `on_failure_with` does: the
                // registry key of the failure this switch is racing towards must be the key of the
                // candidate that is now sending, otherwise a multi-account provider charges the
                // wrong label and one dead account keeps looking healthy.
                self.current_account = target.credential_label.clone();
                self.model = Some(target.model_ref());
                self.failed_here.clear();
                return Some(target);
            }
        }
        None
    }

    /// The model in effect, or a sentinel that matches no candidate when nothing is set yet.
    fn effective_current(&self) -> ModelRef {
        self.model.clone().unwrap_or_else(|| ModelRef { provider_id: String::new(), id: String::new(), variant: None })
    }

    /// Turn start, account dimension: which credential of the current model's integration should
    /// serve. `None` means "keep the current key" — no schedule, no alternative, or nothing free.
    ///
    /// Separate from [`Router::preflight`] on purpose: preflight answers "should the *model* change"
    /// and is gated on `router.enabled`, while this answers "which *key*" and is gated on
    /// `router.account_scheduler`. A user who turns failover off still gets the key scheduler.
    ///
    /// The model is never changed here: only the credential label, and only within the integration
    /// the current model already belongs to. That keeps prompt caching warm on a move (the same
    /// model, the same provider) and keeps this mechanism orthogonal to model failover.
    /// Approved account labels for `current` under an exclusive chain, or `None` when the
    /// chain does not restrict labels (wildcard/unnamed entry, or no exclusive chain).
    pub fn approved_account_labels(&self, current: &ModelRef) -> Option<Vec<String>> {
        if !self.config.exclusive_chain || self.config.chain.is_empty() {
            return None;
        }
        let entries: Vec<&ChainEntry> = self.config.chain.iter()
            .filter(|e| e.provider_id == current.provider_id && (e.model_wildcard || e.model == current.id))
            .collect();
        if entries.iter().any(|e| e.account_wildcard || e.account.is_none()) {
            return None;
        }
        Some(entries.iter().filter_map(|e| e.account.clone()).collect())
    }

    /// Whether scheduler key movement for `current` stays inside the fallback boundary.
    pub fn scheduler_allowed(&self, current: &ModelRef, arena: &Arena<'_>) -> bool {
        let model = arena.catalog.model(&current.provider_id, &current.id);
        let integration = arena.catalog.integration_id(&current.provider_id);
        let allowed = self.config.allowed_providers.is_empty()
            || self.config.allowed_providers.iter().any(|a| a == &current.provider_id || a == &integration);
        if !allowed || !target_allowed(&self.config, &current.provider_id, model) {
            return false;
        }
        !(self.config.exclusive_chain && !self.config.chain.is_empty()
            && !self.config.chain.iter().any(|e| e.provider_id == current.provider_id && (e.model_wildcard || e.model == current.id)))
    }

    #[must_use]
    pub fn schedule_account(&mut self, current: &ModelRef, arena: &Arena<'_>) -> Option<Target> {
        if !self.config.account_scheduler {
            return None;
        }
        if !self.scheduler_allowed(current, arena) {
            return None;
        }
        let schedule = arena.schedule?;
        let choice = schedule.choose(arena.current_account)?;
        if self.config.exclusive_chain && !self.config.chain.is_empty() {
            let approved: Vec<&str> = self.config.chain.iter()
                .filter(|e| e.provider_id == current.provider_id && (e.model_wildcard || e.model == current.id))
                .filter_map(|e| if e.account_wildcard { None } else { e.account.as_deref() })
                .collect();
            let wildcard = self.config.chain.iter().any(|e| e.provider_id == current.provider_id && (e.model_wildcard || e.model == current.id) && e.account_wildcard);
            let unnamed = self.config.chain.iter().any(|e| e.provider_id == current.provider_id && (e.model_wildcard || e.model == current.id) && !e.account_wildcard && e.account.is_none());
            if !wildcard && !unnamed && !approved.contains(&choice.entry.label.as_str()) {
                return None;
            }
        }
        if choice.sticky {
            // Remember which key is serving, so a failure is charged to the same registry entry.
            self.current_account = Some(choice.entry.label.clone());
            return None;
        }
        self.current_account = Some(choice.entry.label.clone());
        Some(Target {
            provider_id: current.provider_id.clone(),
            credential_label: Some(choice.entry.label.clone()),
            model_id: current.id.clone(),
        })
    }

    /// The original error, annotated when the whole candidate list was tried.
    #[must_use]
    pub fn exhausted(&self, error: &SessionError, reason: Reason) -> SessionError {
        // With a chain the chain length is what the user configured; without one (rotation/policy)
        // report what was actually walked. `tried` also holds the user's own starting model.
        let walked = self.tried.len().saturating_sub(1);
        let entries = self.config.chain.len().max(walked);
        let retry = error.retry_after_ms.filter(|ms| *ms > 0).map(|ms| {
            let secs = ms.div_ceil(1000);
            if secs >= 120 {
                format!(" Retry in about {} min.", secs.div_ceil(60))
            } else {
                format!(" Retry in about {secs}s.")
            }
        }).unwrap_or_default();
        let tried = if walked > 0 {
            format!(" (provider router tried all {entries} fallback entries for {})", reason.as_str())
        } else {
            " (no eligible fallback is available)".to_string()
        };
        SessionError {
            message: format!("{}{retry}{tried}", error.message),
            ..error.clone()
        }
    }
}

/// Everything the router needs to know about what exists and what is available right now.
pub struct Arena<'a> {
    pub catalog: &'a Catalog,
    pub accounts: &'a [Credential],
    pub health: &'a health::Health,
    pub now_ms: f64,
    /// The account label the current model is running as, when known.
    pub current_account: Option<&'a str>,
    /// The quota-aware account schedule for the current model's integration, when the
    /// [`crate::scheduler`] is armed and the caller built one. `None` keeps every decision on health
    /// alone, which is the behaviour before the scheduler existed.
    pub schedule: Option<&'a crate::scheduler::Schedule>,
}

/// True only when pricing is known and every charge dimension is zero. Absent pricing is
/// unknown, never free.
pub fn is_known_free(model: &ModelInfo) -> bool {
    !model.cost.is_empty() && model.cost.iter().all(|cost| {
        cost.input == 0.0 && cost.output == 0.0 && cost.cache.read == 0.0 && cost.cache.write == 0.0
    })
}
fn is_free(model: &ModelInfo) -> bool { is_known_free(model) }

/// `(input + output)` USD per million tokens. The base (untiered) entry is the comparable one;
/// a model with only tiered pricing falls back to its first entry.
fn total_cost(model: &ModelInfo) -> Option<f64> {
    if model.cost.is_empty() { return None; }
    let mut worst = 0.0_f64;
    for cost in &model.cost {
        let parts = [cost.input, cost.output, cost.cache.read, cost.cache.write];
        if parts.iter().any(|v| !v.is_finite() || *v < 0.0) { return None; }
        worst = worst.max(parts.iter().sum());
    }
    Some(worst)
}

/// Whether a target is inside the configured fallback boundary. Pricing checks need a catalog
/// model; without one, any pricing boundary fails closed.
pub fn target_allowed(config: &Config, provider_id: &str, model: Option<&ModelInfo>) -> bool {
    if !config.allowed_providers.is_empty() && !config.allowed_providers.iter().any(|a| a == provider_id) {
        return false;
    }
    if config.free_only || config.policy == Policy::FreeFirst {
        return model.is_some_and(is_known_free);
    }
    if let Some(cap) = config.max_cost_per_million {
        return model.and_then(total_cost).is_some_and(|cost| cost <= cap);
    }
    true
}

/// Accounts (credential labels) of one provider/integration, the selected one first. Labels are
/// unique per integration, not globally, so `provider_id` is matched as an integration id — callers
/// pass `catalog.integration_id(provider_id)` for a provider that delegates credentials.
pub fn accounts_of(accounts: &[Credential], provider_id: &str) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for credential in accounts.iter().filter(|c| c.integration_id == provider_id) {
        if !labels.contains(&credential.label) {
            labels.push(credential.label.clone());
        }
    }
    // `store::selected`: `active DESC, time_created DESC, id DESC`. `Credential` carries no
    // timestamps, so the already-active row is moved to the front and the store's order kept.
    if let Some(index) = accounts
        .iter()
        .filter(|c| c.integration_id == provider_id && c.active == Some(true))
        .find_map(|c| labels.iter().position(|label| *label == c.label))
    {
        let selected = labels.remove(index);
        labels.insert(0, selected);
    }
    labels
}

impl<'a> Arena<'a> {
    /// The provider's selected credential label (`accounts_of` first element).
    pub fn selected_label(&self, provider_id: &str) -> Option<String> {
        let integration = self.catalog.integration_id(provider_id);
        accounts_of(self.accounts, &integration).into_iter().next()
    }

    /// Candidates in priority order, deduplicated, excluding `current`. Never includes a model that is
    /// disabled, not chat, or not on an available provider.
    #[must_use]
    pub fn rank(&self, current: &ModelRef, config: &Config) -> Vec<Target> {
        let mut out: Vec<Target> = Vec::new();
        let mut seen: HashSet<(String, String, Option<String>)> = HashSet::new();
        if let Some(target) = self.current_target(current) {
            seen.insert(self.dedupe_key(&target));
        }
        let mut tiers = if config.exclusive_chain && !config.chain.is_empty() {
            [self.chain_tier(current, config), Vec::new(), Vec::new()]
        } else {
            [self.chain_tier(current, config), self.rotate_tier(current, config), self.policy_tier(current, config)]
        };
        for (index, tier) in tiers.iter_mut().enumerate() {
            self.order_by_availability(tier);
            if index == 2 {
                tier.truncate(MAX_POLICY_CANDIDATES);
            }
            for target in tier.drain(..) {
                if seen.insert(self.dedupe_key(&target)) {
                    out.push(target);
                }
            }
        }
        out
    }

    /// Identity of the run in progress, for the dedupe set.
    fn current_target(&self, current: &ModelRef) -> Option<Target> {
        if current.provider_id.is_empty() && current.id.is_empty() {
            return None;
        }
        let account = self
            .current_account
            .map(str::to_string)
            .or_else(|| self.selected_label(&current.provider_id));
        Some(Target {
            provider_id: current.provider_id.clone(),
            credential_label: account,
            model_id: current.id.clone(),
        })
    }

    /// A key that treats "no label" and "the selected label" as the same account: both mean "run on
    /// whatever this provider has selected".
    fn dedupe_key(&self, target: &Target) -> (String, String, Option<String>) {
        let account = target
            .credential_label
            .clone()
            .or_else(|| self.selected_label(&target.provider_id));
        (target.provider_id.clone(), target.model_id.clone(), account)
    }

    /// A concrete candidate, or `None` when the model is unknown, disabled, not chat, or its provider
    /// is not available.
    fn candidate(&self, provider_id: &str, account: Option<String>, model_id: &str, current: &ModelRef, config: &Config) -> Option<Target> {
        let model = self.catalog.model(provider_id, model_id)?;
        if !model.enabled || model.kind.as_deref().unwrap_or("chat") != "chat" {
            return None;
        }
        if !self.catalog.is_available(provider_id) {
            return None;
        }
        if !config.allowed_providers.is_empty()
            && !config.allowed_providers.iter().any(|allowed| allowed == provider_id || allowed == &self.catalog.integration_id(provider_id)) {
            return None;
        }
        if (config.free_only || config.policy == Policy::FreeFirst) && !is_known_free(model) {
            return None;
        }
        if let Some(cap) = config.max_cost_per_million {
            if total_cost(model).is_none_or(|cost| cost > cap) { return None; }
        }
        let credential_label = account.or_else(|| self.default_account(provider_id, model_id, current));
        Some(Target { provider_id: provider_id.to_string(), credential_label, model_id: model_id.to_string() })
    }

    /// The account an unnamed candidate runs as: the run's own account when the candidate is the
    /// current model, otherwise the provider's selected credential.
    fn default_account(&self, provider_id: &str, model_id: &str, current: &ModelRef) -> Option<String> {
        if provider_id == current.provider_id && model_id == current.id {
            if let Some(account) = self.current_account {
                return Some(account.to_string());
            }
        }
        self.selected_label(provider_id)
    }

    /// Tier 1: the declared chain, in order, wildcards expanded.
    fn chain_tier(&self, current: &ModelRef, config: &Config) -> Vec<Target> {
        let mut out = Vec::new();
        for entry in &config.chain {
            out.extend(self.expand(entry, current, config));
        }
        out
    }

    fn expand(&self, entry: &ChainEntry, current: &ModelRef, config: &Config) -> Vec<Target> {
        let models: Vec<String> = if entry.model_wildcard {
            self.provider_ranked(&entry.provider_id, current, config)
        } else {
            vec![entry.model.clone()]
        };
        if models.is_empty() {
            return Vec::new();
        }
        let integration = self.catalog.integration_id(&entry.provider_id);
        let labels: Vec<Option<String>> = if entry.account_wildcard {
            match accounts_of(self.accounts, &integration) {
                // A keyless provider (a local runtime) has no labels: "any account" is still one entry.
                labels if labels.is_empty() => vec![None],
                labels => labels.into_iter().map(Some).collect(),
            }
        } else {
            vec![entry.account.clone()]
        };
        let mut out = Vec::new();
        for model in &models {
            for label in &labels {
                if let Some(target) = self.candidate(&entry.provider_id, label.clone(), model, current, config) {
                    out.push(target);
                }
            }
        }
        out
    }

    /// Provider models under the policy (for a `*` model position), ranked and already
    /// filtered by the full boundary so a wildcard can reach the next approved model.
    fn provider_ranked(&self, provider_id: &str, current: &ModelRef, config: &Config) -> Vec<String> {
        let mut models: Vec<&ModelInfo> = self
            .catalog
            .provider_models(provider_id)
            .into_iter()
            .filter(|model| model.enabled && model.kind.as_deref().unwrap_or("chat") == "chat")
            .collect();
        self.sort_policy(&mut models, &current.id, config.policy);
        models.into_iter()
            .filter(|model| self.candidate(provider_id, None, &model.id, current, config).is_some())
            .map(|model| model.id.clone())
            .collect()
    }

    /// Tier 2: the same model on the provider's other accounts.
    fn rotate_tier(&self, current: &ModelRef, config: &Config) -> Vec<Target> {
        if !config.rotate_accounts || current.provider_id.is_empty() {
            return Vec::new();
        }
        // The current model is already in use, so it is a legitimate candidate: only its provider's
        // availability has to hold, not its own `enabled`/kind flags (it may be a pinned model).
        let Some(model) = self.catalog.model(&current.provider_id, &current.id) else { return Vec::new() };
        if !self.catalog.is_available(&current.provider_id) { return Vec::new(); }
        if !config.allowed_providers.is_empty()
            && !config.allowed_providers.iter().any(|allowed| allowed == &current.provider_id || allowed == &self.catalog.integration_id(&current.provider_id)) {
            return Vec::new();
        }
        if (config.free_only || config.policy == Policy::FreeFirst) && !is_known_free(model) { return Vec::new(); }
        if let Some(cap) = config.max_cost_per_million {
            if total_cost(model).is_none_or(|cost| cost > cap) { return Vec::new(); }
        }
        let integration = self.catalog.integration_id(&current.provider_id);
        // Without a known current account the run is on the selected one.
        let skip = self
            .current_account
            .map(str::to_string)
            .or_else(|| accounts_of(self.accounts, &integration).into_iter().next());
        accounts_of(self.accounts, &integration)
            .into_iter()
            .filter(|label| Some(label) != skip.as_ref())
            .map(|label| Target {
                provider_id: current.provider_id.clone(),
                credential_label: Some(label),
                model_id: current.id.clone(),
            })
            .collect()
    }

    /// Whether the user actually configured this provider/model, as opposed to it merely
    /// existing in the catalog: a stored credential for its integration, explicit enablement in
    /// config (configured/local/env-key providers), the provider already serving this turn, or a
    /// health record showing this exact model worked before (last working).
    fn configured(&self, provider_id: &str, model_id: &str, current: &ModelRef) -> bool {
        if provider_id == current.provider_id {
            return true;
        }
        let integration = self.catalog.integration_id(provider_id);
        if self.accounts.iter().any(|c| c.integration_id == integration) {
            return true;
        }
        if self.catalog.provider(provider_id).is_some_and(|p| p.activation == rally_ai::catalog::Activation::Enabled) {
            return true;
        }
        self.health
            .records()
            .any(|r| r.provider == provider_id && r.model == model_id && r.state == health::State::Ok && r.last_ok > 0.0)
    }

    /// Tier 3: the other configured models, ordered by the policy. Never an unconfigured
    /// catalog sweep (see the module docs).
    fn policy_tier(&self, current: &ModelRef, config: &Config) -> Vec<Target> {
        let mut models: Vec<&ModelInfo> = self
            .catalog
            .available_models()
            .into_iter()
            .filter(|model| model.enabled && model.kind.as_deref().unwrap_or("chat") == "chat")
            .filter(|model| !(model.provider_id == current.provider_id && model.id == current.id))
            .filter(|model| self.configured(&model.provider_id, &model.id, current))
            .collect();
        self.sort_policy(&mut models, &current.id, config.policy);
        models
            .into_iter()
            .filter_map(|model| self.candidate(&model.provider_id, None, &model.id, current, config))
            .collect()
    }

    /// Stable policy ordering of a candidate model list.
    fn sort_policy(&self, models: &mut Vec<&ModelInfo>, current_id: &str, policy: Policy) {
        match policy {
            // A like-for-like swap: the model id the run is already on comes first.
            Policy::SameModelFirst => models.sort_by_key(|model| u8::from(model.id != current_id)),
            Policy::FreeFirst => {
                models.sort_by_key(|model| (u8::from(!is_free(model)), u8::from(model.id != current_id)));
            }
            Policy::Cheapest => models.sort_by(|a, b| {
                match (total_cost(a), total_cost(b)) {
                    (Some(a_cost), Some(b_cost)) => a_cost.partial_cmp(&b_cost).unwrap_or(std::cmp::Ordering::Equal),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }.then(b.time.released.partial_cmp(&a.time.released).unwrap_or(std::cmp::Ordering::Equal))
            }),
        }
    }

    /// Stable: available entries first, then the ones still cooling down, soonest first. Unavailable
    /// entries are reordered, never dropped — if everything is dead the caller still needs a name.
    fn order_by_availability(&self, tier: &mut [Target]) {
        tier.sort_by(|a, b| {
            let (ka, kb) = (key_of(a), key_of(b));
            let available = self.health.available(&ka, self.now_ms);
            let other = self.health.available(&kb, self.now_ms);
            match (available, other) {
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                (true, true) => std::cmp::Ordering::Equal,
                (false, false) => {
                    let a = self.health.remaining_ms(&ka, self.now_ms).unwrap_or(0.0);
                    let b = self.health.remaining_ms(&kb, self.now_ms).unwrap_or(0.0);
                    a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal)
                }
            }
        });
    }
}

/// Cooldown for a failed candidate: `retry_after_ms` when the provider sent a sane one, else
/// `config.cooldown_ms * 2^failures` capped at `config.max_cooldown_ms`.
///
/// Always returns a finite value in `0..=max_cooldown_ms`: a provider is free to send a huge or
/// non-finite `Retry-After`, and honouring it verbatim would park an account for years (or poison
/// the comparison with NaN).
#[must_use]
pub fn cooldown_for(config: &Config, retry_after_ms: Option<f64>, failures: u32) -> f64 {
    let max = if config.max_cooldown_ms.is_finite() { config.max_cooldown_ms.max(0.0) } else { DEFAULT_MAX_COOLDOWN_MS };
    if let Some(retry_after) = retry_after_ms.filter(|ms| ms.is_finite() && *ms >= 0.0) {
        return retry_after.clamp(0.0, max);
    }
    let base = if config.cooldown_ms.is_finite() { config.cooldown_ms.max(0.0) } else { DEFAULT_COOLDOWN_MS };
    // 2^64 already exceeds any sane cap, so clamping the exponent keeps this finite without changing
    // the result for every reachable `failures`.
    let exponential = base * 2f64.powi(failures.min(64) as i32);
    exponential.clamp(0.0, max)
}

/// Only explicit credential/quota evidence warrants trying another key. Generic 429s and
/// overloaded/unreachable endpoints can share a provider-wide limit: do not multiply traffic
/// by the number of stored credentials when the scope is unknown.
/// Limits that pool across every model on the integration, so same-provider failover
/// cannot help: the anonymous free tier (per client/IP) and a workspace budget.
/// Go/model-budget limits are per-model — switching models is their documented remedy.
pub fn provider_wide(error: &SessionError) -> bool {
    matches!(error.kind.as_str(), "provider.free-limit" | "provider.budget-limit")
}

pub fn credential_scoped(error: &SessionError) -> bool {
    if classify_session(error) == Reason::Auth { return true; }
    if classify_session(error) != Reason::RateLimit { return false; }
    // Provider-wide limits pool across every model on the integration: the anonymous free
    // tier's allowance is per client/IP, Go and budget limits per workspace. Another model
    // on the same provider hits the identical refusal, so these are never credential-scoped
    // and must not fail over within the integration.
    if matches!(error.kind.as_str(), "provider.free-limit" | "provider.budget-limit") {
        return false;
    }
    let message = error.message.to_lowercase();
    error.kind.contains("quota") || ["quota", "credit", "session_limit_reached", "per-key", "per key", "per credential", "rpm"]
        .iter().any(|needle| message.contains(needle))
}

/// Record a failed candidate in the registry (via [`health::Health::update`], under the flock).
/// Kinds that are not provider-availability signals (content filters, bad requests) record nothing:
/// a bad request must not poison an otherwise healthy account.
pub fn record_failure(
    global: &rally_util::Global,
    key: health::Key,
    error: &SessionError,
    cooldown_ms: f64,
) -> std::io::Result<()> {
    let Some(state) = health::State::from_kind(&error.kind) else { return Ok(()) };
    let now = health::now_ms();
    let retry_at = now + cooldown_ms.max(0.0);
    health::Health::update(global, now, move |health| {
        health.record_failure(key, state, &error.kind, retry_at, now);
    })
}

/// Record a successful call: clears the cooldown and the failure count for that key.
pub fn record_success(global: &rally_util::Global, key: health::Key) -> std::io::Result<()> {
    let now = health::now_ms();
    health::Health::update(global, now, move |health| health.record_success(key, now))
}

/// Select a stored credential by label through the public credential-store API. Returns false when
/// no credential has that label **on that integration** (the switch still proceeds, with only the
/// model changed).
///
/// The provider is required: labels are unique per integration, not globally, so
/// `100milionseek/personal` and `openai/personal` can both exist. Matching on the label alone would
/// silently activate the other provider's account.
pub async fn activate_credential(store: &dyn CredentialStore, provider_id: &str, label: &str) -> anyhow::Result<bool> {
    let Some(credential) = store
        .all()
        .await?
        .into_iter()
        .find(|c| c.integration_id == provider_id && c.label == label)
    else {
        return Ok(false);
    };
    store.activate(&credential.id).await?;
    Ok(true)
}

/// Record a failover switch in the log. The owner-facing narration is [`notice`] (one collapsed
/// transcript line, excluded from model context); this stays the debug detail.
pub fn log_switch(session_id: &str, from: Option<&ModelRef>, to: &Target, reason: Reason, error: &SessionError) {
    let from = from.map(|m| format!("{}/{}", m.provider_id, m.id)).unwrap_or_else(|| "the current model".into());
    tracing::debug!(
        sessionID = %session_id,
        from = %from,
        to = %to.display(),
        reason = reason.as_str(),
        error = %error.kind,
        "router: switched model"
    );
}

/// Human label for a switch reason, shared by transcript/TUI copy.
pub fn reason_label(reason: Reason) -> &'static str {
    match reason {
        Reason::RateLimit => "rate limit",
        Reason::Auth => "auth failed",
        Reason::Overloaded => "overloaded",
        Reason::Unreachable => "unreachable",
        Reason::Timeout => "timeout",
        Reason::Other => "provider error",
    }
}

/// The structured failover event for one switch (sanitized: labels + kinds only).
pub fn failover_event(
    session_id: &str,
    from: Option<&ModelRef>,
    from_account: Option<&str>,
    to: &Target,
    reason: Reason,
    error: &SessionError,
    retry_at: f64,
) -> health::FailoverEvent {
    health::FailoverEvent {
        at: health::now_ms(),
        session_id: Some(session_id.to_string()),
        from_provider: from.map(|m| m.provider_id.clone()).unwrap_or_default(),
        from_account: from_account.map(str::to_string),
        from_model: from.map(|m| m.id.clone()).unwrap_or_default(),
        to_provider: to.provider_id.clone(),
        to_account: to.credential_label.clone(),
        to_model: to.model_id.clone(),
        reason: reason.as_str().to_string(),
        error_kind: error.kind.clone(),
        retry_at,
    }
}

/// Persist one collapsed failover line in the transcript and record it as the registry's last
/// failover. The synthetic carries `metadata.notice = "provider-failover"`; `lower` excludes it
/// from model context, so it is visible to the owner and invisible to the model. Model/provider
/// switches only — scheduler key moves stay log-only (they are far more frequent).
pub fn notice(
    bus: &Bus,
    global: &rally_util::Global,
    session_id: &str,
    from: Option<&ModelRef>,
    from_account: Option<&str>,
    to: &Target,
    reason: Reason,
    error: &SessionError,
    retry_at: f64,
) {
    let event = failover_event(session_id, from, from_account, to, reason, error, retry_at);
    let stored = event.clone();
    if let Err(e) = health::Health::update(global, health::now_ms(), |health| health.record_failover(stored)) {
        tracing::warn!(sessionID = %session_id, error = %e, "router: could not persist the failover event");
    }
    let mut metadata = Metadata::new();
    metadata.insert("notice".into(), Value::String("provider-failover".into()));
    metadata.insert(
        "failover".into(),
        serde_json::to_value(&event).unwrap_or(Value::Null),
    );
    let from_label = from
        .map(|m| format!("{}/{}", m.provider_id, m.id))
        .unwrap_or_else(|| "the current model".into());
    let text = format!("Switched {from_label} → {}/{} · {}", to.provider_id, to.model_id, reason_label(reason));
    if let Err(e) = bus.commit_one(SessionEvent::Synthetic {
        session_id: session_id.into(),
        text,
        description: Some("Provider failover".into()),
        metadata: Some(metadata),
    }) {
        tracing::warn!(sessionID = %session_id, error = %e, "router: could not record the failover notice");
    }
}

/// Warn once that the router configuration could not be understood, so a typo in `cli.json` is
/// visible instead of silently behaving like the default. The router still runs with its defaults.
pub fn warn(bus: &Bus, session_id: &str, message: &str) -> anyhow::Result<()> {
    bus.commit_one(SessionEvent::Synthetic {
        session_id: session_id.into(),
        text: format!("Provider router configuration problem: {message}"),
        description: Some("provider router".into()),
        metadata: Some(Metadata::new()),
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::str::FromStr;

    use rally_ai::catalog::types::{Cost, ProviderInfo};
    use rally_ai::catalog::{Access, CatalogPlugin, ModelEditor, ProviderEditor};
    use rally_ai::credentials::CredentialValue;

    fn config(enabled: bool, chain: &[&str], on: &[&str]) -> Config {
        Config::from_value(Some(&serde_json::json!({
            "enabled": enabled,
            "chain": chain,
            "on": on,
        })))
    }

    #[test]
    fn target_parses_both_entry_forms() {
        let two = Target::parse("opencode/glm-5.3-flash-free").unwrap();
        assert_eq!(two.provider_id, "opencode");
        assert_eq!(two.model_id, "glm-5.3-flash-free");
        assert_eq!(two.credential_label, None);
        assert_eq!(two.display(), "opencode/glm-5.3-flash-free");

        let three = Target::parse("100milionseek/personal/glm-5.3-flash-free").unwrap();
        assert_eq!(three.provider_id, "100milionseek");
        assert_eq!(three.credential_label.as_deref(), Some("personal"));
        assert_eq!(three.model_id, "glm-5.3-flash-free");
        assert_eq!(three.display(), "100milionseek/personal / glm-5.3-flash-free");

        assert!(Target::parse("only-provider").is_none());
        assert!(Target::parse("a/b/c/d").is_none());
    }

    fn http(status: u16, body: Option<&str>) -> rally_ai::AIError {
        rally_ai::error::http_failure("failed".into(), Some("http://x/v1/chat"), Some(status), &indexmap::IndexMap::new(), body.map(str::to_string))
    }

    // 429/quota → rate_limit, 401 → auth, 500 → overloaded, 400 → other.
    #[test]
    fn classifies_provider_errors() {
        assert_eq!(classify(&http(429, None)), Reason::RateLimit);
        assert_eq!(classify(&http(402, Some(r#"{"error":{"code":"insufficient_quota"}}"#))), Reason::RateLimit);
        assert_eq!(classify(&rally_ai::AIError::new(rally_ai::ErrorKind::QuotaExceeded { retry_after_ms: None }, "quota")), Reason::RateLimit);
        assert_eq!(classify(&http(401, None)), Reason::Auth);
        assert_eq!(classify(&http(500, None)), Reason::Overloaded);
        assert_eq!(classify(&http(503, None)), Reason::Overloaded);
        assert_eq!(classify(&http(400, None)), Reason::Other);
        assert_eq!(classify(&http(404, None)), Reason::Other);
    }

    #[test]
    fn ai_and_session_classifiers_agree() {
        let errors = [
            http(429, None),
            http(402, Some(r#"{"error":{"code":"insufficient_quota"}}"#)),
            http(401, None),
            http(500, None),
            http(400, None),
            rally_ai::AIError::new(rally_ai::ErrorKind::Timeout { timeout_ms: None }, "timeout"),
            rally_ai::AIError::transport(rally_ai::error::TransportOperation::Request, "DNS", Some("ENOTFOUND"), None),
        ];
        for error in errors {
            assert_eq!(classify(&error), classify_session(&crate::errors::from_ai(&error)), "{}", error.message);
        }
    }

    #[test]
    fn config_is_on_by_default_but_can_be_disabled() {
        // No `router` key at all: fully armed, policy tier included, no `cli.json` edit needed.
        let default = Config::from_value(None);
        assert!(default.is_active(), "the router is on out of the box");
        assert_eq!(default.policy, Policy::SameModelFirst);
        assert!(default.chain.is_empty() && !default.rotate_accounts, "the policy tier is what has candidates");
        assert_eq!(default.on, DEFAULT_ON.to_vec());
        assert!(!default.on.contains(&Reason::Other), "`Other` is never a default trigger");

        // Explicit opt-outs still work: `enabled: false`, or an empty `on`.
        assert!(!config(false, &["a/b"], &["rate_limit"]).is_active());
        assert!(!config(true, &["a/b"], &[]).is_active(), "an empty `on` disables every trigger");
        assert!(!config(false, &[], &[]).is_active());
        assert!(config(true, &["a/b"], &["rate_limit"]).is_active());
        assert!(config(true, &[], &["rate_limit"]).is_active(), "the policy tier alone arms it");
        assert!(!config(false, &["a/b"], &["rate_limit"]).triggers(Reason::RateLimit), "`enabled: false` overrides the rest");

        // A `router` block that exists but says nothing is the same as no block at all.
        let empty = Config::from_value(Some(&serde_json::json!({})));
        assert!(empty.is_active(), "an empty `router` object is the default, not an opt-out");

        // `Config::default()` is the same policy tier, documented as `same_model_first`: a like-for-like
        // swap to the same model id on another provider first, then the rest in catalog order.
        let built = Config::default();
        assert!(built.is_active());
        assert_eq!(built.policy, Policy::SameModelFirst);

        // `on` still filters: only the listed reasons fire.
        assert!(!config(true, &["a/b"], &["rate_limit"]).triggers(Reason::Timeout));

        assert_eq!(Reason::from_str("quota"), Ok(Reason::RateLimit));
        assert!(Reason::from_str("other").is_err());
    }

    /// The router is on by default, so a one-model catalog (or a fully tried one) reaches
    /// `on_failure_with` with nothing to walk. That must be the ordinary failure path: the original
    /// error, not "(provider router tried all 0 fallback entries …)".
    #[test]
    fn an_active_router_with_nothing_to_try_keeps_the_original_error() {
        let catalog = models(&[("a", &["m1"])]);
        let accounts: [Credential; 0] = [];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        // An active config with no chain and no rotation: exactly the default.
        let config = Config::from_value(None);
        assert!(config.is_active());
        let mut router = Router::new(config);
        router.set_model(ref_of("a", "m1"));
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::No, "the only model is the one that just failed");
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m1"), "the turn stays where it is");

        // Every candidate already tried: also nothing new to try.
        let catalog = models(&[("a", &["m1"]), ("b", &["m2"])]);
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };
        let mut router = Router::new(Config::from_value(None));
        router.set_model(ref_of("a", "m1"));
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::To(Target::parse("b/m2").unwrap()));
        // `tried` now holds m1 and m2, so the second failure is genuine exhaustion, not a silent `No`.
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::Exhausted);
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::No, "the same failure twice reports once");
    }

    /// A turn with nowhere to go must be untouched by the always-on default: `preflight` keeps the
    /// current model even when the registry says it is cooling down, because switching is only the
    /// right answer when a candidate exists. That is the invariant an active-by-default router has to
    /// keep for a single-model catalog — the failure of this test would mean every user with one
    /// model suddenly pays a context reload (or loses the model) for a failover that cannot happen.
    #[test]
    fn preflight_with_nothing_to_rank_keeps_the_current_model_even_when_it_is_cooling() {
        let catalog = models(&[("a", &["m1"])]);
        let accounts: [Credential; 0] = [];
        let mut health = health::Health::default();
        cooling(&mut health, health::Key::new("a", None, "m1"), 120_000.0);
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let mut router = Router::new(Config::from_value(None));
        assert!(router.is_active(), "the default is active; that is exactly why this must not switch");
        assert_eq!(router.preflight(&ref_of("a", "m1"), &arena), None, "no candidate: no switch");
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m1"), "the turn stays on the model it had");

        // And the failure after it keeps the original error instead of claiming exhaustion.
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::No);
    }

    fn failure(router: &mut Router, reason: Reason) -> Switch {
        router.on_failure(reason)
    }

    #[test]
    fn chain_walks_once_then_reports_exhausted() {
        let mut router = Router::new(config(true, &["a/m1", "b/label/m2"], &["rate_limit", "auth", "overloaded"]));
        router.set_model(ModelRef { provider_id: "user".into(), id: "m0".into(), variant: None });

        // The user's model was tried first; its failure walks to the first chain entry.
        assert_eq!(failure(&mut router, Reason::RateLimit), Switch::To(Target::parse("a/m1").unwrap()));
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m1"));

        // That entry fails the same way: walk on, never back to a used entry.
        assert_eq!(failure(&mut router, Reason::RateLimit), Switch::To(Target::parse("b/label/m2").unwrap()));
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m2"));

        // Every entry has been used: the caller fails with the original error.
        assert_eq!(failure(&mut router, Reason::RateLimit), Switch::Exhausted);
        assert_eq!(failure(&mut router, Reason::RateLimit), Switch::No);
    }

    #[test]
    fn disabled_router_is_a_no_op() {
        let mut router = Router::new(config(false, &["a/m1", "b/m2"], &["rate_limit", "auth", "overloaded"]));
        router.set_model(ModelRef { provider_id: "user".into(), id: "m0".into(), variant: None });
        assert_eq!(router.model(), None);
        for reason in [Reason::RateLimit, Reason::Auth, Reason::Overloaded, Reason::Unreachable, Reason::Timeout] {
            assert_eq!(failure(&mut router, reason), Switch::No);
        }
    }

    #[test]
    fn other_errors_never_switch() {
        let mut router = Router::new(config(true, &["a/m1"], &["rate_limit", "auth", "overloaded"]));
        router.set_model(ModelRef { provider_id: "user".into(), id: "m0".into(), variant: None });
        assert_eq!(failure(&mut router, Reason::Other), Switch::No);
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m0"));
        // A reason the user did not opt into is also ignored.
        assert_eq!(failure(&mut router, Reason::Timeout), Switch::No);
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m0"));
        assert_eq!(failure(&mut router, Reason::RateLimit), Switch::To(Target::parse("a/m1").unwrap()));
    }

    #[test]
    fn provider_wide_limits_are_not_credential_scoped() {
        // The anonymous free tier pools per client/IP: another model on the same
        // integration hits the identical refusal, so it must never rotate within it.
        for kind in ["provider.free-limit", "provider.budget-limit"] {
            let error = SessionError::new(kind, "Free usage limit reached");
            assert!(!credential_scoped(&error), "{kind}");
        }
        let quota = SessionError::new("provider.quota", "quota exceeded for this key");
        assert!(credential_scoped(&quota), "per-key quota still rotates");
        assert_eq!(Config::default().max_wait_ms, 900_000.0, "queue wait capped at 15m by default");
    }

    #[test]
    fn exhausted_names_the_retry_wait() {
        let router = Router::new(config(true, &[], &["rate_limit"]));
        let mut error = SessionError::new("provider.free-limit", "Free usage limit reached.");
        error.retry_after_ms = Some(3_759_000);
        let annotated = router.exhausted(&error, Reason::RateLimit);
        assert!(annotated.message.contains("Retry in about 63 min."), "{}", annotated.message);
        assert!(annotated.message.contains("no eligible fallback"), "{}", annotated.message);
    }

    #[test]
    fn exhausted_keeps_the_original_error_kind() {
        let router = Router::new(config(true, &["a/m1"], &["rate_limit"]));
        let error = SessionError::new("provider.rate-limit", "Rate limit exceeded");
        let annotated = router.exhausted(&error, Reason::RateLimit);
        assert_eq!(annotated.kind, error.kind);
        assert!(annotated.message.starts_with("Rate limit exceeded"));
        assert!(annotated.message.contains("no eligible fallback"), "configured-but-untried chain must not claim tried: {}", annotated.message);
    }

    /// Labels are unique per integration, not globally, so `a/personal` and `b/personal` can both
    /// exist. Selecting the chain entry's account must not pick the other provider's row.
    #[tokio::test]
    async fn a_labelled_target_activates_that_providers_account_only() {
        use rally_ai::credentials::store::{CreateCredential, CredentialStore, MemoryCredentialStore};

        let store = MemoryCredentialStore::new();
        let add = |integration: &str, label: &str| {
            let mut input = CreateCredential::new(integration, CredentialValue::key("sk-test"));
            input.label = Some(label.into());
            input
        };
        let a = store.create(add("100milionseek", "personal")).await.unwrap();
        let b = store.create(add("openai", "personal")).await.unwrap();

        // The real regression: a label that exists only on *other* integrations is not a match.
        // Matching on the label alone would return true here and switch the wrong account.
        assert!(!activate_credential(&store, "numes", "personal").await.unwrap());
        assert!(!activate_credential(&store, "100milionseek", "work").await.unwrap());

        // Asking for the 100milionseek account leaves openai's selection untouched.
        assert!(activate_credential(&store, "100milionseek", "personal").await.unwrap());
        let active = |credential: &rally_ai::credentials::Credential| {
            let credential = credential.clone();
            let store = &store;
            async move {
                let rows = store.all().await.unwrap();
                rows.iter()
                    .find(|c| c.id == credential.id)
                    .and_then(|c| c.active)
                    .unwrap_or(false)
            }
        };
        assert!(active(&a).await, "the 100milionseek row is its integration's selection");
        // `active` is per integration, so openai keeps its own selected row.
        assert!(active(&b).await, "openai keeps its own selection");
    }

    // -----------------------------------------------------------------------------------------
    // Fixtures: a catalog of `provider → [(model, input, output)]`, plain credentials, a health
    // registry, and the temp `Global` the recording helpers write through.
    // -----------------------------------------------------------------------------------------

    struct ProviderFold(Box<dyn FnMut(&mut ProviderEditor)>);

    impl CatalogPlugin for ProviderFold {
        fn providers(&mut self, editor: &mut ProviderEditor) {
            (self.0)(editor)
        }
        fn models(&mut self, _editor: &mut ModelEditor<'_>) {}
    }

    /// Every provider is added in declaration order, so the policy tier's stable order is predictable.
    /// Providers are explicitly enabled: they stand for configured providers, which is what the
    /// policy tier may fail over to. `catalog_unconfigured` is the catalog-only variant.
    fn catalog(providers: &[(&str, Vec<(&str, f64, f64)>)]) -> Catalog {
        build_catalog(providers, true)
    }

    fn catalog_unconfigured(providers: &[(&str, Vec<(&str, f64, f64)>)]) -> Catalog {
        build_catalog(providers, false)
    }

    fn build_catalog(providers: &[(&str, Vec<(&str, f64, f64)>)], enabled: bool) -> Catalog {
        let spec: Vec<(String, Vec<(String, f64, f64)>)> = providers
            .iter()
            .map(|(provider, models)| {
                ((*provider).to_string(), models.iter().map(|(id, input, output)| ((*id).to_string(), *input, *output)).collect())
            })
            .collect();
        let plugin = ProviderFold(Box::new(move |editor: &mut ProviderEditor| {
            for (provider, models) in &spec {
                let mut info = ProviderInfo::empty(provider);
                if enabled {
                    info.activation = rally_ai::catalog::Activation::Enabled;
                }
                let models = models
                    .iter()
                    .map(|(id, input, output)| {
                        let mut model = ModelInfo::default_for(provider, id);
                        model.cost = vec![Cost { input: *input, output: *output, ..Default::default() }];
                        model
                    })
                    .collect();
                editor.add(info, models, None);
            }
        }));
        let mut plugins: Vec<Box<dyn CatalogPlugin + '_>> = vec![Box::new(plugin)];
        Catalog::build(&mut plugins, &Access::new())
    }

    /// A catalog where every model costs 2/2 (neither free nor the cheapest).
    fn models(spec: &[(&str, &[&str])]) -> Catalog {
        let owned: Vec<(&str, Vec<(&str, f64, f64)>)> =
            spec.iter().map(|(provider, ids)| (*provider, ids.iter().map(|id| (*id, 2.0, 2.0)).collect())).collect();
        catalog(&owned)
    }

    fn credential(integration: &str, label: &str, active: bool) -> Credential {
        Credential {
            id: format!("{integration}-{label}"),
            integration_id: integration.into(),
            label: label.into(),
            value: CredentialValue::key("sk-test"),
            active: Some(active),
        }
    }

    fn global(root: &Path) -> rally_util::Global {
        let dir = |p: &str| {
            let d = root.join(p);
            std::fs::create_dir_all(&d).unwrap();
            d
        };
        rally_util::Global {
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

    const NOW: f64 = 1_700_000_000_000.0;

    fn cooling(health: &mut health::Health, key: health::Key, retry_in_ms: f64) {
        health.record_failure(key, health::State::RateLimited, "provider.rate-limit", NOW + retry_in_ms, NOW);
    }

    fn ref_of(provider: &str, id: &str) -> ModelRef {
        ModelRef { provider_id: provider.into(), id: id.into(), variant: None }
    }

    fn ids(targets: &[Target]) -> Vec<String> {
        targets.iter().map(Target::display).collect()
    }

    #[test]
    fn wildcard_entry_parses_and_expands_over_every_account() {
        // Parsing: `*` is a placeholder, not a literal account/model, and `fixed()` refuses it.
        let any = ChainEntry::parse("p/*/*").unwrap();
        assert_eq!(any.provider_id, "p");
        assert!(any.account_wildcard);
        assert_eq!(any.account, None);
        assert!(any.model_wildcard);
        assert!(any.fixed().is_none());

        let best = ChainEntry::parse("p/*").unwrap();
        assert!(best.model_wildcard);
        assert_eq!(best.account, None);
        assert!(best.fixed().is_none());

        let label = ChainEntry::parse("p/*/m1").unwrap();
        assert!(label.account_wildcard);
        assert!(!label.model_wildcard);
        assert!(label.fixed().is_none());

        // A plain entry is still concrete, exactly like `Target::parse`.
        assert_eq!(ChainEntry::parse("p/label/m1").unwrap().fixed(), Target::parse("p/label/m1"));
        assert!(ChainEntry::parse("p").is_none());
        assert!(ChainEntry::parse("a/b/c/d").is_none());

        // Expansion: one model on every label of the integration, the selected account first.
        let catalog = models(&[("p", &["m1"])]);
        let accounts = [credential("p", "second", false), credential("p", "personal", true)];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };
        let config = config(true, &["p/*/*"], &["rate_limit"]);

        let ranked = arena.rank(&ref_of("other", "m0"), &config);
        assert_eq!(ids(&ranked), ["p/personal / m1", "p/second / m1"]);
        assert_eq!(accounts_of(&accounts, "p"), vec!["personal".to_string(), "second".to_string()]);
    }

    #[test]
    fn a_fixed_chain_beats_the_policy() {
        // `m2` is far cheaper, but the chain names `m1`: the chain is an instruction.
        let catalog = catalog(&[("a", vec![("m1", 10.0, 10.0)]), ("b", vec![("m2", 0.0, 0.0)])]);
        let accounts: [Credential; 0] = [];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let mut config = config(true, &["a/m1"], &["rate_limit"]);
        config.policy = Policy::Cheapest;
        let ranked = arena.rank(&ref_of("user", "m0"), &config);
        assert_eq!(ranked.first(), Some(&Target::parse("a/m1").unwrap()));
        assert_eq!(ids(&ranked), ["a/m1"], "a chain is an exclusive approved boundary by default");
    }

    // Regression: a quota failure on the configured default swept the unconfigured catalog and
    // hung on a free model nobody chose (`opencode/flint-40b-free`). The policy tier may only
    // offer configured providers (credential, explicit enablement, current provider, or a model
    // health shows working before), and only a bounded number of them.
    #[test]
    fn policy_tier_never_sweeps_unconfigured_catalog_models() {
        // `free` is catalog-only (Auto, no credential); `paid` has a credential; `worked` was
        // seen working before. Current provider `a` is configured by being in use.
        let cat = catalog_unconfigured(&[
            ("a", vec![("m1", 5.0, 5.0), ("m2", 5.0, 5.0)]),
            ("free", vec![("flint-40b-free", 0.0, 0.0)]),
            ("paid", vec![("m3", 5.0, 5.0)]),
            ("worked", vec![("m4", 5.0, 5.0)]),
        ]);
        let accounts = [credential("paid", "personal", true)];
        let mut health = health::Health::default();
        health.record_success(health::Key::new("worked", None, "m4"), NOW);
        let arena = Arena { catalog: &cat, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };
        let mut config = config(true, &[], &["rate_limit"]);
        // Cheapest, not FreeFirst: free-first now excludes paid candidates entirely (spending
        // boundary), which would hide the configured-only sweep this test checks.
        config.policy = Policy::Cheapest;
        let ranked = arena.rank(&ref_of("a", "m1"), &config);
        assert!(ranked.iter().all(|t| t.provider_id != "free"), "unconfigured free catalog model swept: {:?}", ids(&ranked));
        assert_eq!(ids(&ranked).len(), 3, "same-provider, credentialed and last-working only: {:?}", ids(&ranked));

        // With no configured alternative at all there is no switch: the original quota error
        // surfaces instead of a catalog sweep.
        let cat = catalog_unconfigured(&[("a", vec![("m1", 5.0, 5.0)]), ("free", vec![("flint-40b-free", 0.0, 0.0)])]);
        let accounts: [Credential; 0] = [];
        let health = health::Health::default();
        let arena = Arena { catalog: &cat, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };
        let mut router = Router::new(Config::from_value(None));
        router.set_model(ref_of("a", "m1"));
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::No);

        // The sweep is bounded even among configured providers.
        let many = catalog(&[
            ("a", vec![("m1", 5.0, 5.0)]),
            ("b", vec![("m2", 5.0, 5.0), ("m3", 5.0, 5.0), ("m4", 5.0, 5.0), ("m5", 5.0, 5.0), ("m6", 5.0, 5.0), ("m7", 5.0, 5.0)]),
        ]);
        let arena = Arena { catalog: &many, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };
        let ranked = arena.rank(&ref_of("a", "m1"), &config);
        assert_eq!(ranked.len(), MAX_POLICY_CANDIDATES);
    }

    #[test]
    fn same_model_first_prefers_the_same_model_on_another_provider() {
        let catalog = models(&[("a", &["m1"]), ("b", &["m9"]), ("c", &["m1"])]);
        let accounts: [Credential; 0] = [];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let config = config(true, &[], &["rate_limit"]);
        let ranked = arena.rank(&ref_of("a", "m1"), &config);
        assert_eq!(ranked.first().map(|t| t.provider_id.as_str()), Some("c"), "the same model id on another provider leads");
        assert!(ranked.iter().all(|target| !(target.provider_id == "a" && target.model_id == "m1")), "never the current model");
    }

    #[test]
    fn free_first_puts_zero_cost_models_ahead() {
        let catalog = catalog(&[("a", vec![("m1", 5.0, 5.0)]), ("b", vec![("m2", 0.0, 0.0)]), ("c", vec![("m3", 1.0, 1.0)])]);
        let accounts: [Credential; 0] = [];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let mut config = config(true, &[], &["rate_limit"]);
        config.policy = Policy::FreeFirst;
        let ranked = arena.rank(&ref_of("a", "m1"), &config);
        assert_eq!(ranked.first().map(|t| t.model_id.as_str()), Some("m2"), "the free model leads");
        assert_eq!(ids(&ranked), ["b/m2"], "paid and unknown-pricing models are excluded");
    }

    #[test]
    fn allowed_providers_and_cost_cap_are_hard_boundaries() {
        let catalog = catalog(&[("a", vec![("m1", 5.0, 5.0)]), ("b", vec![("m2", 0.0, 0.0)]), ("c", vec![("m3", 0.0, 0.0)])]);
        let accounts: [Credential; 0] = [];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };
        let mut config = config(true, &[], &["rate_limit"]);
        config.allowed_providers = vec!["c".into()];
        assert_eq!(ids(&arena.rank(&ref_of("a", "m1"), &config)), ["c/m3"]);
        config.allowed_providers.clear();
        config.max_cost_per_million = Some(0.0);
        assert_eq!(ids(&arena.rank(&ref_of("a", "m1"), &config)), ["b/m2", "c/m3"]);
    }

    #[test]
    fn cheapest_orders_by_input_plus_output_cost() {
        // Totals: m3 = 3, m2 = 1, m4 = 2.
        let catalog = catalog(&[
            ("a", vec![("m1", 20.0, 20.0)]),
            ("b", vec![("m3", 1.0, 2.0)]),
            ("c", vec![("m2", 0.5, 0.5)]),
            ("d", vec![("m4", 2.0, 0.0)]),
        ]);
        let accounts: [Credential; 0] = [];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let mut config = config(true, &[], &["rate_limit"]);
        config.policy = Policy::Cheapest;
        let ranked = arena.rank(&ref_of("a", "m1"), &config);
        assert_eq!(ids(&ranked), ["c/m2", "d/m4", "b/m3"]);
    }

    #[test]
    fn rotate_accounts_emits_the_same_model_on_the_other_labels() {
        let catalog = models(&[("p", &["m1"])]);
        let accounts = [
            credential("p", "one", true),
            credential("p", "two", false),
            credential("p", "three", false),
            credential("other", "one", true),
        ];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: Some("one"), schedule: None };

        let mut config = config(true, &[], &["rate_limit"]);
        config.rotate_accounts = true;
        assert!(config.is_active(), "rotation only runs under an active router");

        let ranked = arena.rank(&ref_of("p", "m1"), &config);
        assert_eq!(ids(&ranked), ["p/two / m1", "p/three / m1"], "every other label, never the current one");

        // With no concrete chain entry the arena-less walk has nothing to expand: that is the normal
        // retry path, not exhaustion.
        let mut router = Router::new(config);
        router.set_model(ref_of("p", "m1"));
        assert_eq!(router.on_failure(Reason::RateLimit), Switch::No);
    }

    #[test]
    fn unavailable_candidates_sort_last_but_are_never_dropped() {
        // Catalog order puts the cooling-down provider first; availability must reorder, not filter.
        let catalog = models(&[("b", &["m2"]), ("a", &["m1"])]);
        let accounts: [Credential; 0] = [];
        let mut health = health::Health::default();
        cooling(&mut health, health::Key::new("b", None, "m2"), 300_000.0);
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let config = config(true, &[], &["rate_limit"]);
        let ranked = arena.rank(&ref_of("user", "m0"), &config);
        assert_eq!(ids(&ranked), ["a/m1", "b/m2"], "available first, cooling last");
        assert!(ranked.iter().any(|target| target.model_id == "m2"), "an unavailable candidate is still named");
    }

    #[test]
    fn preflight_switches_only_when_the_current_model_is_in_cooldown() {
        let catalog = models(&[("a", &["m1"]), ("b", &["m2"])]);
        let accounts: [Credential; 0] = [];
        let mut health = health::Health::default();
        cooling(&mut health, health::Key::new("a", None, "m1"), 120_000.0);
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let mut router = Router::new(config(true, &["b/m2"], &["rate_limit"]));
        let switched = router.preflight(&ref_of("a", "m1"), &arena).expect("a cooling model must move");
        assert_eq!(switched, Target::parse("b/m2").unwrap());
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m2"));

        // The switch is marked tried, so the turn does not bounce back on the next failure.
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::Exhausted);
    }

    #[test]
    fn preflight_keeps_the_account_in_step_with_the_model_it_switched_to() {
        // `100milionseek/*/glm` on two labels: the first is cooling down, so preflight must move to
        // the second *and* remember that it is now running as that label. If it kept the dead label,
        // the next failure would be charged to `personal` and `work` would never back off.
        let catalog = models(&[("a", &["m1"])]);
        let accounts = [credential("a", "personal", true), credential("a", "work", false)];
        let mut health = health::Health::default();
        cooling(&mut health, health::Key::new("a", Some("personal".into()), "m1"), 120_000.0);
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: Some("personal"),
            schedule: None,
        };

        let mut router = Router::new(config(true, &["a/*/m1"], &["rate_limit"]));
        router.set_account(Some("personal".into()));
        let switched = router.preflight(&ref_of("a", "m1"), &arena).expect("the cooling label must move");
        assert_eq!(switched.credential_label.as_deref(), Some("work"));
        assert_eq!(router.current_account(), Some("work"), "the new label is the one that will send");

        // A failure now must land on `work`'s key, not on the label being left behind.
        let mut health = health.clone();
        let key = health::Key::new("a", router.current_account().map(str::to_string), "m1");
        health.record_failure(key.clone(), health::State::RateLimited, "provider.rate-limit", NOW, NOW);
        assert_eq!(health.get(&key).map(|r| r.failures), Some(1), "charged to the label in use");
        assert_eq!(
            health.get(&health::Key::new("a", Some("personal".into()), "m1")).map(|r| r.failures),
            Some(1),
            "the original failure is untouched"
        );
    }

    #[test]
    fn preflight_returns_none_when_the_model_is_available() {
        let catalog = models(&[("a", &["m1"]), ("b", &["m2"])]);
        let accounts: [Credential; 0] = [];
        let mut health = health::Health::default();
        // A record whose cooldown already expired still means available.
        health.record_failure(
            health::Key::new("a", None, "m1"),
            health::State::RateLimited,
            "provider.rate-limit",
            NOW - 1_000.0,
            NOW - 60_000.0,
        );
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let mut router = Router::new(config(true, &["b/m2"], &["rate_limit"]));
        assert_eq!(router.preflight(&ref_of("a", "m1"), &arena), None);
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m1"), "the turn stays where it is");
    }

    #[test]
    fn one_failure_produces_exactly_one_switch() {
        let catalog = models(&[("a", &["m1"]), ("b", &["m2"]), ("c", &["m3"])]);
        let accounts: [Credential; 0] = [];
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &accounts, health: &health, now_ms: NOW, current_account: None, schedule: None };

        let mut router = Router::new(config(true, &["b/m2", "c/m3"], &["rate_limit", "auth"]));
        router.set_model(ref_of("a", "m1"));

        // One failure: exactly one candidate consumed, not the whole chain.
        match router.on_failure_with(Reason::RateLimit, &arena) {
            Switch::To(target) => assert_eq!(target, Target::parse("b/m2").unwrap()),
            other => panic!("expected one switch to b/m2, got {other:?}"),
        }
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m2"));

        // A reason the user did not opt into changes nothing at all.
        assert_eq!(router.on_failure_with(Reason::Timeout, &arena), Switch::No);
        assert_eq!(router.model().map(|m| m.id.as_str()), Some("m2"));

        // The next failure advances exactly one more step.
        assert_eq!(router.on_failure_with(Reason::Auth, &arena), Switch::To(Target::parse("c/m3").unwrap()));
        // Nothing left: the same failure twice reports exhaustion once, then stops.
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::Exhausted);
        assert_eq!(router.on_failure_with(Reason::RateLimit, &arena), Switch::No);
    }

    #[test]
    fn cooldown_grows_exponentially_and_is_capped() {
        let mut config = Config::default();
        assert_eq!((config.cooldown_ms, config.max_cooldown_ms), (60_000.0, 900_000.0));
        assert_eq!(cooldown_for(&config, None, 0), 60_000.0);
        assert_eq!(cooldown_for(&config, None, 1), 120_000.0);
        assert_eq!(cooldown_for(&config, None, 3), 480_000.0);
        assert_eq!(cooldown_for(&config, None, 4), 900_000.0, "capped");
        assert_eq!(cooldown_for(&config, None, 400), 900_000.0, "capped without overflowing");
        assert_eq!(cooldown_for(&config, Some(7_500.0), 6), 7_500.0, "the provider's own retry-after wins");

        config.cooldown_ms = 0.0;
        assert_eq!(cooldown_for(&config, None, 3), 0.0, "a zero base never cools down");
    }

    #[test]
    fn a_hostile_retry_after_cannot_park_an_account_forever() {
        let mut config = Config::default();

        // A provider asking for a day is honoured…
        assert_eq!(cooldown_for(&config, Some(86_400_000.0), 0), 900_000.0, "clamped to the cap");
        // …but one asking for a century, infinity or NaN cannot outlive the configured cap.
        assert_eq!(cooldown_for(&config, Some(f64::INFINITY), 0), 60_000.0, "non-finite retry-after is ignored");
        assert_eq!(cooldown_for(&config, Some(f64::NAN), 0), 60_000.0);
        assert_eq!(cooldown_for(&config, Some(-5.0), 0), 60_000.0, "a negative retry-after is ignored");

        // A corrupt configured base or cap still yields a finite, non-negative value.
        config.cooldown_ms = f64::NAN;
        config.max_cooldown_ms = f64::INFINITY;
        let value = cooldown_for(&config, None, 2);
        assert!(value.is_finite() && value >= 0.0, "{value}");
    }

    #[test]
    fn a_content_filter_failure_records_no_health_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let global = global(tmp.path());
        let key = health::Key::new("a", None, "m1");

        let filtered = SessionError::new("provider.content-filter", "blocked by policy");
        record_failure(&global, key.clone(), &filtered, 60_000.0).unwrap();
        assert_eq!(health::Health::load(&global).records().count(), 0, "a content filter must not poison an account");

        let rate_limited = SessionError::new("provider.rate-limit", "429");
        record_failure(&global, key.clone(), &rate_limited, 60_000.0).unwrap();
        let loaded = health::Health::load(&global);
        let record = loaded.get(&key).expect("a rate limit is recorded");
        assert_eq!(record.state, health::State::RateLimited);
        assert_eq!(record.kind, "provider.rate-limit");
        assert!(record.retry_at > health::now_ms(), "a cooldown was set");

        record_success(&global, key.clone()).unwrap();
        let record = health::Health::load(&global).get(&key).cloned().unwrap();
        assert_eq!(record.state, health::State::Ok);
        assert_eq!(record.retry_at, 0.0);
    }

    #[test]
    fn an_unknown_policy_is_reported_not_silently_defaulted() {
        let decoded = Config::from_value(Some(&serde_json::json!({"enabled": true, "policy": "cheapestt"})));
        assert!(!decoded.enabled && !decoded.wait_for_reset, "invalid boundary config fails closed");
        let error = decoded.policy_error.expect("the typo is reported");
        assert!(error.contains("cheapestt"), "{error}");

        // The new keys decode with their documented defaults when absent…
        let defaults = Config::from_value(Some(&serde_json::json!({"enabled": true})));
        assert_eq!(defaults.policy, Policy::SameModelFirst);
        assert!(!defaults.rotate_accounts);
        assert_eq!((defaults.cooldown_ms, defaults.max_cooldown_ms), (60_000.0, 900_000.0));
        assert!(defaults.policy_error.is_none());

        // …and decode exactly when present.
        let configured = Config::from_value(Some(&serde_json::json!({
            "enabled": true,
            "policy": "cheapest",
            "rotate_accounts": true,
            "cooldown_ms": 5_000.0,
            "max_cooldown_ms": 20_000.0,
        })));
        assert_eq!(configured.policy, Policy::Cheapest);
        assert!(configured.rotate_accounts);
        assert_eq!((configured.cooldown_ms, configured.max_cooldown_ms), (5_000.0, 20_000.0));
        assert!(configured.policy_error.is_none());

        // Exact strings only: the schema accepts these three names and nothing else.
        for name in ["same_model_first", "free_first", "cheapest"] {
            assert_eq!(Policy::from_str(name).unwrap().as_str(), name);
        }
        assert!(Policy::from_str("CHEAPEST").is_err());
        assert!(Policy::from_str("same-modelfirst").is_err());
    }

    #[test]
    fn invalid_boundary_config_fails_closed() {
        for value in [
            serde_json::json!({"chain": ["not-a-target"]}),
            serde_json::json!({"allowed_provider": ["a"]}),
            serde_json::json!({"free_only": "yes"}),
            serde_json::json!({"max_cost_per_million": -1}),
            serde_json::json!({"on": ["rate-limit"]}),
        ] {
            let decoded = Config::from_value(Some(&value));
            assert!(!decoded.is_active() && !decoded.wait_for_reset && decoded.policy_error.is_some(), "{value}");
        }
    }

    #[test]
    fn total_cost_uses_worst_tier_and_rejects_unknown_dimensions() {
        let mut model = ModelInfo::default_for("a", "m1");
        model.cost = vec![
            Cost { input: 1.0, output: 1.0, ..Default::default() },
            Cost { tier: Some(rally_ai::catalog::CostTier::context(100_000)), input: 9.0, output: 9.0, ..Default::default() },
        ];
        assert_eq!(total_cost(&model), Some(18.0));
        model.cost[0].cache.read = -1.0;
        assert_eq!(total_cost(&model), None);
        assert!(!is_known_free(&model));
        // Catalog-free is not spending-free: zero input/output with unknown cache pricing
        // remains ineligible for free-only failover.
        model.cost = vec![Cost {
            input: 0.0,
            output: 0.0,
            cache: rally_ai::catalog::CostCache { read: -1.0, write: -1.0 },
            ..Default::default()
        }];
        assert!(model.catalog_free());
        assert!(!is_known_free(&model));
        assert_eq!(total_cost(&model), None);
    }

    #[test]
    fn reset_wait_budget_is_total_per_turn() {
        let mut config = Config::default();
        config.max_wait_ms = 1_000.0;
        let mut router = Router::new(config);
        assert!(router.reserve_wait(600.0));
        assert!(!router.reserve_wait(600.0));
        assert!(router.reserve_wait(400.0));
    }

    #[test]
    fn the_account_scheduler_is_off_by_default_and_its_own_switch() {
        let defaults = Config::from_value(Some(&serde_json::json!({"enabled": true})));
        assert!(!defaults.account_scheduler, "an existing user sees no change");
        assert!(!Config::default().account_scheduler);

        let on = Config::from_value(Some(&serde_json::json!({"enabled": true, "account_scheduler": true})));
        assert!(on.account_scheduler);

        // Turning failover off must not turn the scheduler off: it is a pre-emptive mechanism, and
        // `enabled: false` is the failover opt-out. `is_active` must not gate it.
        let both = Config::from_value(Some(&serde_json::json!({"enabled": false, "account_scheduler": true})));
        assert!(!both.is_active(), "the reactive router is disarmed");
        assert!(both.account_scheduler, "the scheduler is still armed");
        let router = Router::new(both);
        assert!(router.account_scheduler());
    }

    fn plan(entries: Vec<crate::scheduler::ScheduleEntry>) -> crate::scheduler::Schedule {
        crate::scheduler::Schedule::new(entries)
    }

    #[test]
    fn schedule_account_keeps_the_current_key_while_it_has_room() {
        let catalog = models(&[("p", &["m1"])]);
        let accounts = [credential("p", "one", true), credential("p", "two", false)];
        let health = health::Health::default();
        let schedule = plan(vec![
            crate::scheduler::ScheduleEntry::new("one").with_quota(400_000_000.0, Some(500_000_000.0)),
            crate::scheduler::ScheduleEntry::new("two").with_quota(490_000_000.0, Some(500_000_000.0)),
        ]);
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: Some("one"),
            schedule: Some(&schedule),
        };

        let mut config = config(false, &[], &["rate_limit"]);
        config.account_scheduler = true;
        let mut router = Router::new(config);
        // Sticky: no target, the model and the label stay put.
        assert!(router.schedule_account(&ref_of("p", "m1"), &arena).is_none());
        assert_eq!(router.current_account(), Some("one"), "the serving key is remembered");
    }

    #[test]
    fn schedule_account_moves_to_the_freest_key_and_never_changes_the_model() {
        let catalog = models(&[("p", &["m1"])]);
        let accounts = [credential("p", "one", true), credential("p", "two", false), credential("p", "three", false)];
        let health = health::Health::default();
        let schedule = plan(vec![
            crate::scheduler::ScheduleEntry::new("one").with_quota(1_000.0, Some(500_000_000.0)),
            crate::scheduler::ScheduleEntry::new("two").with_quota(300_000_000.0, Some(500_000_000.0)),
            crate::scheduler::ScheduleEntry::new("three").with_quota(450_000_000.0, Some(500_000_000.0)),
        ]);
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: Some("one"),
            schedule: Some(&schedule),
        };

        let mut config = config(false, &[], &["rate_limit"]);
        config.account_scheduler = true;
        let mut router = Router::new(config);
        let target = router.schedule_account(&ref_of("p", "m1"), &arena).expect("the spent key must move");
        assert_eq!(target.credential_label.as_deref(), Some("three"), "the most remaining quota of the free keys");
        assert_eq!((target.provider_id.as_str(), target.model_id.as_str()), ("p", "m1"), "same model, same provider");
        assert_eq!(router.current_account(), Some("three"));
        assert!(router.model().is_none(), "the account scheduler never sets a model override");
    }

    #[test]
    fn schedule_account_does_nothing_when_disarmed_or_unscheduled() {
        let catalog = models(&[("p", &["m1"])]);
        let accounts = [credential("p", "one", true), credential("p", "two", false)];
        let health = health::Health::default();
        let schedule = plan(vec![
            crate::scheduler::ScheduleEntry::new("one").with_quota(0.0, Some(500_000_000.0)),
            crate::scheduler::ScheduleEntry::new("two").with_quota(400_000_000.0, None),
        ]);

        // Disarmed: even a plan that says "move" is ignored.
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: Some("one"),
            schedule: Some(&schedule),
        };
        let mut router = Router::new(config(true, &[], &["rate_limit"]));
        assert!(router.schedule_account(&ref_of("p", "m1"), &arena).is_none());
        assert_eq!(router.current_account(), None, "a disarmed scheduler remembers nothing");

        // Armed but with no schedule (a keyless provider, or an unbuilt plan): unchanged.
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: Some("one"),
            schedule: None,
        };
        let mut config = config(true, &[], &["rate_limit"]);
        config.account_scheduler = true;
        let mut router = Router::new(config);
        assert!(router.schedule_account(&ref_of("p", "m1"), &arena).is_none());
    }

    #[test]
    fn schedule_account_without_a_known_current_key_picks_the_best_one() {
        // The session never chose a key (a fresh session on a provider whose selected label was
        // removed): the best free key is a better answer than an unknown one.
        let catalog = models(&[("p", &["m1"])]);
        let accounts = [credential("p", "one", true), credential("p", "two", false)];
        let health = health::Health::default();
        let schedule = plan(vec![
            crate::scheduler::ScheduleEntry::new("one").with_quota(100_000_000.0, None),
            crate::scheduler::ScheduleEntry::new("two").with_quota(200_000_000.0, None),
        ]);
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: None,
            schedule: Some(&schedule),
        };
        let mut config = config(true, &[], &["rate_limit"]);
        config.account_scheduler = true;
        let mut router = Router::new(config);
        // The global default is not this fresh session's assignment.
        let target = router.schedule_account(&ref_of("p", "m1"), &arena).expect("fresh assignment");
        assert_eq!(target.credential_label.as_deref(), Some("two"));
        assert_eq!(router.current_account(), Some("two"));
    }

    #[test]
    fn account_limits_survive_cli_decode_and_have_no_default_rpm() {
        let input = serde_json::json!({"router": {"account_scheduler": true, "account_limits": {
            "p": {"rpm": 5, "concurrency": 5},
            "p/large": {"rpm": 30, "concurrency": 10}
        }}});
        let decoded = rally_config::cli::schema::decode(&input).unwrap();
        let config = Config::from_value(decoded.get("router"));
        assert_eq!(config.account_limits["p"].rpm.unwrap().get(), 5);
        assert_eq!(config.account_limits["p/large"].concurrency.unwrap().get(), 10);
        assert!(crate::scheduler::AccountLimits::default().rpm.is_none());
        for invalid in [serde_json::json!(0), serde_json::json!(-1), serde_json::json!(1.5)] {
            assert!(rally_config::cli::schema::decode(&serde_json::json!({
                "router": {"account_limits": {"p": {"rpm": invalid}}}
            })).is_none());
        }
    }

    #[test]
    fn preflight_does_not_assign_the_global_default_or_disturb_a_healthy_binding() {
        let catalog = models(&[("a", &["m1"])]);
        let accounts = [credential("a", "default", true), credential("a", "session", false)];
        let mut health = health::Health::default();
        cooling(&mut health, health::Key::new("a", Some("default".into()), "m1"), 120_000.0);
        let mut config = config(true, &["a/*/m1"], &["rate_limit"]);
        config.account_scheduler = true;
        let mut router = Router::new(config);
        let arena = Arena {
            catalog: &catalog, accounts: &accounts, health: &health,
            now_ms: NOW, current_account: None, schedule: None,
        };
        assert!(router.preflight(&ref_of("a", "m1"), &arena).is_none());
        assert_eq!(router.current_account(), None, "admission owns fresh assignments");
        let arena = Arena { current_account: Some("session"), ..arena };
        assert!(router.preflight(&ref_of("a", "m1"), &arena).is_none());
        assert_eq!(router.current_account(), Some("session"));
        assert_eq!(router.on_failure_scoped(Reason::Overloaded, &arena, false), Switch::No);
    }

    #[test]
    fn unknown_rate_limit_scope_is_not_a_license_to_sweep_keys() {
        assert!(!credential_scoped(&SessionError::new("provider.rate-limit", "server busy")));
        assert!(!credential_scoped(&SessionError::new("provider.overloaded", "service overloaded")));
        assert!(credential_scoped(&SessionError::new("provider.rate-limit", "daily quota reached")));
        assert!(credential_scoped(&SessionError::new("provider.rate-limit", "session_limit_reached")));
    }
}
