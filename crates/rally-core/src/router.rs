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
//!   credential and the [`crate::health`] registry) it also knows every other candidate: the same
//!   model on another provider, the same model on another account, free models, the cheapest model.
//!   It sorts them by the configured [`Policy`] and puts the accounts that are available right now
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
    /// Free models first, then paid ones; each group ordered like `SameModelFirst`.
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
    /// Cap on the price of a switch (HO-35): a candidate may cost at most this multiple of the
    /// failed model's base-tier `(input + output)` price. `1.0` never switches upward.
    pub max_price_multiplier: f64,
    /// Skip the price cap entirely (HO-35's documented escape and rollback).
    pub allow_expensive: bool,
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
    /// HO-36 experiment: when every credential of the model in effect is unusable, switch to a
    /// same-provider model whose own pool has a usable key (`router.quota_model_switch`, off by
    /// default).
    pub quota_model_switch: bool,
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
            max_price_multiplier: DEFAULT_MAX_PRICE_MULTIPLIER,
            allow_expensive: false,
            account_scheduler: false,
            account_limits: Default::default(),
            cooldown_ms: DEFAULT_COOLDOWN_MS,
            max_cooldown_ms: DEFAULT_MAX_COOLDOWN_MS,
            quota_model_switch: false,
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

/// A switch may cost at most this multiple of the failed model's base price when
/// `router.max_price_multiplier` is not written (HO-35): `1.0` means never upward.
pub const DEFAULT_MAX_PRICE_MULTIPLIER: f64 = 1.0;

/// Cooldown of a first failure, in milliseconds.
pub const DEFAULT_COOLDOWN_MS: f64 = 60_000.0;
/// Cap of the exponential cooldown, in milliseconds.
pub const DEFAULT_MAX_COOLDOWN_MS: f64 = 900_000.0;

/// Every reason the router switches on when `on` is not written: the provider-availability signals.
/// `Other` is deliberately absent — a malformed request must never hop providers.
pub const DEFAULT_ON: [Reason; 5] =
    [Reason::RateLimit, Reason::Auth, Reason::Overloaded, Reason::Unreachable, Reason::Timeout];

impl Config {
    /// Decode the `router` sub-object of a decoded `cli.json`. An absent or unreadable block yields
    /// the always-on default; only an explicit `enabled: false` (or an empty `on`) disables it.
    pub fn from_value(value: Option<&Value>) -> Config {
        let Some(object) = value.and_then(Value::as_object) else { return Config::default() };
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
        // A zero, negative or non-finite multiplier would disable or invert the guard, so it is
        // treated as unwritten: the safe default is the tighter cap, never "anything goes".
        let max_price_multiplier = object
            .get("max_price_multiplier")
            .and_then(Value::as_f64)
            .filter(|multiple| multiple.is_finite() && *multiple > 0.0)
            .unwrap_or(DEFAULT_MAX_PRICE_MULTIPLIER);
        let allow_expensive = object.get("allow_expensive").and_then(Value::as_bool).unwrap_or(false);
        let account_scheduler = object.get("account_scheduler").and_then(Value::as_bool).unwrap_or(false);
        let account_limits = object.get("account_limits").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        let cooldown_ms = milliseconds(object.get("cooldown_ms")).unwrap_or(DEFAULT_COOLDOWN_MS);
        let max_cooldown_ms = milliseconds(object.get("max_cooldown_ms")).unwrap_or(DEFAULT_MAX_COOLDOWN_MS);
        let quota_model_switch = object.get("quota_model_switch").and_then(Value::as_bool).unwrap_or(false);
        Config { enabled, chain, on, policy, rotate_accounts, max_price_multiplier, allow_expensive, account_scheduler, account_limits, cooldown_ms, max_cooldown_ms, quota_model_switch, policy_error }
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
        let decoded = raw.as_ref().and_then(rally_config::cli::schema::decode);
        Config::from_value(decoded.as_ref().and_then(|d| d.get("router")))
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

    fn triggers(&self, reason: Reason) -> bool {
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

/// One switch the router made, with both sides of the price comparison (HO-35). The runner's
/// `log_switch` narrates the models; this record is what proves the cost guard admitted the target.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    /// The model in effect before the switch (`None` at turn start before any model is set).
    pub from: Option<ModelRef>,
    /// Base-tier `(input + output)` USD per million tokens of `from`, when the catalog prices it.
    pub from_price: Option<f64>,
    pub to: Target,
    /// Base-tier price of `to`, when the catalog prices it.
    pub to_price: Option<f64>,
    pub reason: Reason,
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
    /// The last switch with its price comparison (HO-35), kept for the caller and the tests.
    last_decision: Option<Decision>,
}

impl Router {
    pub fn new(config: Config) -> Router {
        Router { config, model: None, tried: HashSet::new(), failed_here: HashSet::new(), current_account: None, last_decision: None }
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

    /// The last switch the router made, with both model refs and their prices (HO-35).
    pub fn last_decision(&self) -> Option<&Decision> {
        self.last_decision.as_ref()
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

    /// The model in effect, whatever the failover switch says: the account scheduler may make a
    /// quota-driven switch while `router.enabled` is off (HO-36).
    pub fn model_in_effect(&self) -> Option<&ModelRef> {
        self.model.as_ref()
    }

    /// HO-36: make a quota-driven model switch the model in effect, with the credential chosen
    /// for it. Unlike [`Router::set_model`] this applies when a model is already set: it is a
    /// switch, not the turn's starting point.
    pub fn apply_quota_switch(&mut self, model: ModelRef, account: Option<String>) {
        self.tried.insert((model.provider_id.clone(), model.id.clone(), account.clone()));
        self.current_account = account;
        self.model = Some(model);
        self.failed_here.clear();
    }

    /// Record which account label the model in effect is running as, so a failure is charged to the
    /// right credential. Called from the runner once the request's credential is known.
    pub fn set_account(&mut self, account: Option<&str>) {
        self.current_account = account.map(str::to_string);
    }

    /// Decide what a failure of `reason` means, without an [`Arena`]: walk the hand-written chain, in
    /// declared order. Wildcard entries cannot be expanded without the catalog, so they are skipped
    /// here — the runner should call [`Router::on_failure_with`].
    pub fn on_failure(&mut self, reason: Reason) -> Switch {
        if !self.config.triggers(reason) || !self.failed_here.insert(reason) {
            return Switch::No;
        }
        let mut walked = false;
        for entry in &self.config.chain {
            let Some(target) = entry.fixed() else { continue };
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
            if !credential_scoped && arena.catalog.integration_id(&target.provider_id) == arena.catalog.integration_id(&current.provider_id) {
                continue;
            }
            if self.tried.insert(target.key()) {
                self.current_account = target.credential_label.clone();
                self.model = Some(target.model_ref());
                self.failed_here.clear();
                self.record_decision(&current, &target, reason, arena);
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
        for target in arena.rank(&current, &self.config) {
            if self.tried.insert(target.key()) {
                // Keep the account in step with the model, exactly as `on_failure_with` does: the
                // registry key of the failure this switch is racing towards must be the key of the
                // candidate that is now sending, otherwise a multi-account provider charges the
                // wrong label and one dead account keeps looking healthy.
                self.current_account = target.credential_label.clone();
                self.model = Some(target.model_ref());
                self.failed_here.clear();
                self.record_decision(&current, &target, Reason::RateLimit, arena);
                return Some(target);
            }
        }
        None
    }

    /// The model in effect, or a sentinel that matches no candidate when nothing is set yet.
    fn effective_current(&self) -> ModelRef {
        self.model.clone().unwrap_or_else(|| ModelRef { provider_id: String::new(), id: String::new(), variant: None })
    }

    /// Keep the switch with both prices (HO-35) and put the comparison in the debug log the
    /// runner already uses for switches. The runner's `log_switch` narrates the models; this is
    /// the record that proves the guard admitted the target.
    fn record_decision(&mut self, from: &ModelRef, to: &Target, reason: Reason, arena: &Arena<'_>) {
        let from_ref = (!from.provider_id.is_empty() || !from.id.is_empty()).then(|| from.clone());
        let from_price = from_ref.as_ref().and_then(|model| arena.price(model));
        let to_price = arena
            .catalog
            .model(&to.provider_id, &to.model_id)
            .and_then(price);
        tracing::debug!(
            from = %from_ref.as_ref().map(|m| format!("{}/{}", m.provider_id, m.id)).unwrap_or_else(|| "the current model".into()),
            from_price_usd_per_mtok = ?from_price,
            to = %to.display(),
            to_price_usd_per_mtok = ?to_price,
            reason = reason.as_str(),
            "router: cost-guarded switch decision"
        );
        self.last_decision = Some(Decision {
            from: from_ref,
            from_price,
            to: to.clone(),
            to_price,
            reason,
        });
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
    #[must_use]
    pub fn schedule_account(&mut self, current: &ModelRef, arena: &Arena<'_>) -> Option<Target> {
        if !self.config.account_scheduler {
            return None;
        }
        let schedule = arena.schedule?;
        let choice = schedule.choose(arena.current_account)?;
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
        SessionError {
            message: format!(
                "{} (provider router tried all {} fallback entries for {})",
                error.message,
                entries,
                reason.as_str()
            ),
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

/// True when every cost entry's input price is zero — exactly `registry.rs`' `is_free`.
fn is_free(model: &ModelInfo) -> bool {
    !model.cost.iter().any(|cost| cost.input > 0.0)
}

/// `(input + output)` USD per million tokens of the base (untiered) entry, or the first entry
/// when only tiered pricing exists. `None` when the catalog has no price at all, which is
/// different from a free model (`Some(0.0)`): the router's cost guard must not mistake one for
/// the other (HO-35).
pub fn price(model: &ModelInfo) -> Option<f64> {
    let base = model.cost.iter().find(|cost| cost.tier.is_none()).or_else(|| model.cost.first())?;
    Some(base.input + base.output)
}

/// `(input + output)` USD per million tokens, with an unpriced model treated as free for
/// ordering (the `cheapest` policy). The guard uses [`price`], never this.
fn total_cost(model: &ModelInfo) -> f64 {
    price(model).unwrap_or(0.0)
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

    /// Base-tier `(input + output)` USD per million tokens of a model ref, when the catalog prices
    /// it. The same scalar the `cheapest` policy sorts by (HO-35).
    pub fn price(&self, model: &ModelRef) -> Option<f64> {
        self.catalog.model(&model.provider_id, &model.id).and_then(price)
    }

    /// HO-35's cost guard: may this candidate replace `current` under `config`?
    ///
    /// The same model on another account is always allowed (it is not a price move). Otherwise a
    /// candidate is admitted when `allow_expensive` is set, or when both prices are known and the
    /// candidate costs at most `max_price_multiplier` times the current one. An unpriced *current*
    /// model gives no basis for comparison, so failover is kept; a priced current model with an
    /// unpriced candidate cannot be proven not to be dearer, so it is refused unless
    /// `allow_expensive`.
    fn price_allowed(&self, target: &Target, current: &ModelRef, config: &Config) -> bool {
        if config.allow_expensive {
            return true;
        }
        if target.provider_id == current.provider_id && target.model_id == current.id {
            return true;
        }
        let to = self.catalog.model(&target.provider_id, &target.model_id).and_then(price);
        match (self.price(current), to) {
            (Some(from), Some(to)) => to <= from * config.max_price_multiplier + f64::EPSILON,
            (None, _) => true,
            (Some(_), None) => false,
        }
    }

    /// Candidates in priority order, deduplicated, excluding `current`. Never includes a model that is
    /// disabled, not chat, or not on an available provider. The policy tier is additionally bounded
    /// by HO-35's price guard unless `allow_expensive` is set.
    #[must_use]
    pub fn rank(&self, current: &ModelRef, config: &Config) -> Vec<Target> {
        let mut out: Vec<Target> = Vec::new();
        let mut seen: HashSet<(String, String, Option<String>)> = HashSet::new();
        if let Some(target) = self.current_target(current) {
            seen.insert(self.dedupe_key(&target));
        }
        let mut tiers =
            [self.chain_tier(current, config), self.rotate_tier(current, config), self.policy_tier(current, config)];
        for tier in &mut tiers {
            self.order_by_availability(tier);
            for target in tier.drain(..) {
                if !self.price_allowed(&target, current, config) {
                    continue;
                }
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
    fn candidate(&self, provider_id: &str, account: Option<String>, model_id: &str, current: &ModelRef) -> Option<Target> {
        let model = self.catalog.model(provider_id, model_id)?;
        if !model.enabled || model.kind.as_deref().unwrap_or("chat") != "chat" {
            return None;
        }
        if !self.catalog.is_available(provider_id) {
            return None;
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
            self.provider_best(&entry.provider_id, &current.id, config.policy).into_iter().collect()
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
                if let Some(target) = self.candidate(&entry.provider_id, label.clone(), model, current) {
                    out.push(target);
                }
            }
        }
        out
    }

    /// The provider's best model under the policy (for a `*` model position).
    fn provider_best(&self, provider_id: &str, current_id: &str, policy: Policy) -> Option<String> {
        let mut models: Vec<&ModelInfo> = self
            .catalog
            .provider_models(provider_id)
            .into_iter()
            .filter(|model| model.enabled && model.kind.as_deref().unwrap_or("chat") == "chat")
            .collect();
        self.sort_policy(&mut models, current_id, policy);
        models.first().map(|model| model.id.clone())
    }

    /// Tier 2: the same model on the provider's other accounts.
    fn rotate_tier(&self, current: &ModelRef, config: &Config) -> Vec<Target> {
        if !config.rotate_accounts || current.provider_id.is_empty() {
            return Vec::new();
        }
        // The current model is already in use, so it is a legitimate candidate: only its provider's
        // availability has to hold, not its own `enabled`/kind flags (it may be a pinned model).
        if self.catalog.model(&current.provider_id, &current.id).is_none() || !self.catalog.is_available(&current.provider_id) {
            return Vec::new();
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

    /// Tier 3: everything else the catalog offers, ordered by the policy.
    fn policy_tier(&self, current: &ModelRef, config: &Config) -> Vec<Target> {
        let mut models: Vec<&ModelInfo> = self
            .catalog
            .available_models()
            .into_iter()
            .filter(|model| model.enabled && model.kind.as_deref().unwrap_or("chat") == "chat")
            .filter(|model| !(model.provider_id == current.provider_id && model.id == current.id))
            .collect();
        self.sort_policy(&mut models, &current.id, config.policy);
        models
            .into_iter()
            .filter_map(|model| self.candidate(&model.provider_id, None, &model.id, current))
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
                total_cost(a)
                    .partial_cmp(&total_cost(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(b.time.released.partial_cmp(&a.time.released).unwrap_or(std::cmp::Ordering::Equal))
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
pub fn credential_scoped(error: &SessionError) -> bool {
    if classify_session(error) == Reason::Auth { return true; }
    if classify_session(error) != Reason::RateLimit { return false; }
    let message = error.message.to_lowercase();
    error.kind.contains("quota") || ["quota", "session_limit_reached", "per-key", "per key", "per credential", "rpm"]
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

/// Record a failover switch in the log. **Not** in the transcript: a pool of rotating credentials
/// makes the router switch constantly, and a synthetic message per switch buried the conversation.
/// The switch itself is unchanged; only its narration went away. A configuration problem is still
/// user-facing — that is [`warn`].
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

// ---------- quota-aware model choice (HO-36, experiment) ----------

/// HO-36: one candidate model with the turn-start schedule the scheduler built for it. The
/// caller (the runner's admission loop) prepares these; nothing here builds a schedule itself.
#[derive(Debug, Clone)]
pub struct QuotaCandidate {
    pub model: ModelRef,
    pub schedule: crate::scheduler::Schedule,
}

/// HO-36: whether the experiment is on. Off by default; `router.quota_model_switch` in
/// `cli.json` turns it on.
pub fn quota_model_switch_enabled(config: &Config) -> bool {
    config.quota_model_switch
}

/// HO-36 (experiment): when the experiment is on and **every** key of `current` is unusable, the
/// first same-provider candidate whose own credential pool has a usable key. `None` - the
/// default, and the answer whenever one key of `current` can still run - leaves the split exactly
/// as it is: the turn waits for a key of its model.
///
/// This adds no orchestration: it is one decision the existing admission loop can consult, and
/// it never changes the model when the current pool has a usable key.
pub fn quota_model_switch<'a>(
    current: &ModelRef,
    arena: &Arena<'_>,
    candidates: &'a [QuotaCandidate],
    enabled: bool,
) -> Option<&'a QuotaCandidate> {
    if !enabled || candidates.is_empty() {
        return None;
    }
    // Only a quota-aware turn can decide this: without a schedule nothing is known to be exhausted.
    let schedule = arena.schedule?;
    if !schedule.exhausted(arena.current_account) {
        return None;
    }
    let current_family = arena.catalog.model(&current.provider_id, &current.id).and_then(|m| m.family.clone());
    candidates.iter().find(|candidate| {
        if candidate.model == *current || candidate.model.provider_id != current.provider_id {
            return false;
        }
        let family = arena.catalog.model(&candidate.model.provider_id, &candidate.model.id).and_then(|m| m.family.clone());
        if let (Some(a), Some(b)) = (&current_family, &family)
            && a != b
        {
            return false;
        }
        candidate.schedule.choose(None).is_some()
    })
}

/// Record a quota-driven model switch: a debug line and one synthetic transcript message. The
/// caller calls it once per switch, after [`quota_model_switch`] returned a candidate.
pub fn log_quota_switch(bus: &Bus, session_id: &str, from: &ModelRef, to: &ModelRef) -> anyhow::Result<()> {
    let label = |m: &ModelRef| format!("{}/{}", m.provider_id, m.id);
    tracing::debug!(
        sessionID = %session_id,
        from = %label(from),
        to = %label(to),
        "router: switched model after the credential pool was exhausted"
    );
    bus.commit_one(SessionEvent::Synthetic {
        session_id: session_id.into(),
        text: format!(
            "Provider router switched from {} to {}: every credential of the previous model was out of quota, cooling down or without a request slot.",
            label(from),
            label(to)
        ),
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
    fn exhausted_keeps_the_original_error_kind() {
        let router = Router::new(config(true, &["a/m1"], &["rate_limit"]));
        let error = SessionError::new("provider.rate-limit", "Rate limit exceeded");
        let annotated = router.exhausted(&error, Reason::RateLimit);
        assert_eq!(annotated.kind, error.kind);
        assert!(annotated.message.starts_with("Rate limit exceeded"));
        assert!(annotated.message.contains("tried all 1 fallback entries for rate_limit"));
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
    fn catalog(providers: &[(&str, Vec<(&str, f64, f64)>)]) -> Catalog {
        let spec: Vec<(String, Vec<(String, f64, f64)>)> = providers
            .iter()
            .map(|(provider, models)| {
                ((*provider).to_string(), models.iter().map(|(id, input, output)| ((*id).to_string(), *input, *output)).collect())
            })
            .collect();
        let plugin = ProviderFold(Box::new(move |editor: &mut ProviderEditor| {
            for (provider, models) in &spec {
                let info = ProviderInfo::empty(provider);
                let models = models
                    .iter()
                    .map(|(id, input, output)| {
                        let mut model = ModelInfo::default_for(provider, id);
                        // A negative price means "the catalog has no price at all" (HO-35 tests).
                        model.cost = if *input < 0.0 {
                            vec![]
                        } else {
                            vec![Cost { input: *input, output: *output, ..Default::default() }]
                        };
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
        assert!(ranked.iter().any(|target| target.model_id == "m2"), "the policy tier still follows the chain");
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
        assert_eq!(ids(&ranked), ["b/m2", "c/m3"], "then the paid ones; the current model is never a candidate");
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
        assert_eq!(decoded.policy, Policy::default());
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

    // ---- HO-35: the router cost guard --------------------------------------------------------

    fn target_models(targets: &[Target]) -> Vec<String> {
        targets.iter().map(|target| format!("{}/{}", target.provider_id, target.model_id)).collect()
    }

    /// HO-35: the default never picks a dearer model; `allow_expensive` restores the old ranking.
    #[test]
    fn the_price_guard_never_switches_upward_by_default() {
        let catalog = catalog(&[("p1", vec![("big", 10.0, 30.0), ("cheap", 1.0, 4.0), ("dear", 20.0, 60.0)])]);
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &[], health: &health, now_ms: NOW, current_account: None, schedule: None };
        let current = ref_of("p1", "big");
        let config = config(true, &[], &["rate_limit"]);
        let ranked = target_models(&arena.rank(&current, &config));
        assert!(ranked.contains(&"p1/cheap".to_string()), "{ranked:?}");
        assert!(!ranked.contains(&"p1/dear".to_string()), "a dearer model is not a default switch: {ranked:?}");
        let mut expensive = config.clone();
        expensive.allow_expensive = true;
        assert!(target_models(&arena.rank(&current, &expensive)).contains(&"p1/dear".to_string()));
    }

    /// HO-35: the multiplier widens the cap without removing it.
    #[test]
    fn the_price_multiplier_allows_a_bounded_increase() {
        let catalog = catalog(&[("p1", vec![("big", 10.0, 30.0), ("mid", 15.0, 45.0), ("huge", 100.0, 300.0)])]);
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &[], health: &health, now_ms: NOW, current_account: None, schedule: None };
        let current = ref_of("p1", "big");
        let mut config = config(true, &[], &["rate_limit"]);
        assert!(target_models(&arena.rank(&current, &config)).is_empty(), "both alternatives cost more than 1.0x");
        config.max_price_multiplier = 2.0;
        assert_eq!(target_models(&arena.rank(&current, &config)), ["p1/mid"], "60 <= 40 * 2");
        config.max_price_multiplier = 10.0;
        assert_eq!(target_models(&arena.rank(&current, &config)), ["p1/mid", "p1/huge"], "400 <= 40 * 10");
    }

    /// HO-35: an unpriced candidate is refused when the current model is priced; an unpriced
    /// current model cannot be compared, so failover is kept.
    #[test]
    fn an_unknown_price_is_handled_consistently() {
        // A negative price is the fixture's "no cost entry" marker.
        let catalog = catalog(&[("p1", vec![("big", 10.0, 30.0), ("unknown", -1.0, -1.0)])]);
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &[], health: &health, now_ms: NOW, current_account: None, schedule: None };
        let config = config(true, &[], &["rate_limit"]);
        let ranked = target_models(&arena.rank(&ref_of("p1", "big"), &config));
        assert!(!ranked.contains(&"p1/unknown".to_string()), "unproven is not allowed by default: {ranked:?}");
        let mut expensive = config.clone();
        expensive.allow_expensive = true;
        assert!(target_models(&arena.rank(&ref_of("p1", "big"), &expensive)).contains(&"p1/unknown".to_string()));
        // The current model itself is unpriced: there is no basis to block, so the priced candidate stays.
        let ranked = target_models(&arena.rank(&ref_of("p1", "unknown"), &config));
        assert!(ranked.contains(&"p1/big".to_string()), "{ranked:?}");
    }

    /// HO-35: the switch record carries both model refs and both prices, on the failure and the
    /// preflight path.
    #[test]
    fn the_decision_records_both_model_prices() {
        let catalog = catalog(&[("p1", vec![("big", 10.0, 30.0), ("cheap", 1.0, 4.0)])]);
        let health = health::Health::default();
        let arena = Arena { catalog: &catalog, accounts: &[], health: &health, now_ms: NOW, current_account: None, schedule: None };
        let mut router = Router::new(config(true, &[], &["rate_limit"]));
        router.set_model(ref_of("p1", "big"));
        let Switch::To(target) = router.on_failure_with(Reason::RateLimit, &arena) else { panic!("a switch") };
        let decision = router.last_decision().expect("recorded");
        assert_eq!(decision.from.as_ref().unwrap().id, "big");
        assert_eq!(decision.from_price, Some(40.0));
        assert_eq!(decision.to.model_id, target.model_id);
        assert_eq!(decision.to_price, Some(5.0));
        assert_eq!(decision.reason, Reason::RateLimit);

        // The preflight path records the same shape.
        let mut health = health::Health::default();
        cooling(&mut health, health::Key::new("p1", None, "big"), 60_000.0);
        let arena = Arena { catalog: &catalog, accounts: &[], health: &health, now_ms: NOW, current_account: None, schedule: None };
        let mut router = Router::new(config(true, &[], &["rate_limit"]));
        assert!(router.preflight(&ref_of("p1", "big"), &arena).is_some());
        let decision = router.last_decision().expect("recorded");
        assert_eq!(decision.from_price, Some(40.0));
        assert_eq!(decision.to_price, Some(5.0));
    }

    /// HO-35: the multiplier decodes safely. A zero, negative or non-numeric value is ignored in
    /// favour of the tighter default, never treated as "anything goes".
    #[test]
    fn the_price_guard_config_decodes_safely() {
        let decoded = Config::from_value(Some(&serde_json::json!({"max_price_multiplier": 2.5, "allow_expensive": true})));
        assert_eq!(decoded.max_price_multiplier, 2.5);
        assert!(decoded.allow_expensive);
        for bad in [serde_json::json!(0), serde_json::json!(-1), serde_json::json!("2")] {
            let decoded = Config::from_value(Some(&serde_json::json!({"max_price_multiplier": bad})));
            assert_eq!(decoded.max_price_multiplier, DEFAULT_MAX_PRICE_MULTIPLIER);
            assert!(!decoded.allow_expensive);
        }
    }

    // ---- HO-36: quota-aware model choice (experiment) ----

    fn quota_entry(label: &str, remaining: f64) -> crate::scheduler::ScheduleEntry {
        crate::scheduler::ScheduleEntry::new(label).with_quota(remaining, Some(500_000_000.0))
    }

    fn candidate(model: ModelRef, entries: Vec<crate::scheduler::ScheduleEntry>) -> QuotaCandidate {
        QuotaCandidate { model, schedule: plan(entries) }
    }

    /// HO-36: while any key of the current model can run, the model never changes.
    #[test]
    fn quota_switch_waits_while_any_key_of_the_model_can_run() {
        let catalog = models(&[("p", &["big", "small"])]);
        let accounts = [credential("p", "one", true), credential("p", "two", false)];
        let health = health::Health::default();
        let current = ref_of("p", "big");
        let current_schedule = plan(vec![quota_entry("one", 1.0), quota_entry("two", 450_000_000.0)]);
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: Some("one"),
            schedule: Some(&current_schedule),
        };
        let candidates = vec![candidate(ref_of("p", "small"), vec![quota_entry("one", 500_000_000.0)])];
        assert!(quota_model_switch(&current, &arena, &candidates, true).is_none(), "another key still serves");
    }

    /// HO-36: once every key is unusable, the first same-provider candidate with a usable key is
    /// chosen; a candidate with no usable key or on another provider is skipped; disabling the
    /// experiment restores the split exactly.
    #[test]
    fn quota_switch_moves_only_to_a_usable_same_provider_candidate() {
        let catalog = models(&[("p", &["big", "small"]), ("q", &["other"])]);
        let accounts = [credential("p", "one", true), credential("p", "two", false)];
        let health = health::Health::default();
        let current = ref_of("p", "big");
        let exhausted = plan(vec![
            quota_entry("one", 10.0),
            crate::scheduler::ScheduleEntry::new("two").with_available(false),
        ]);
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: Some("one"),
            schedule: Some(&exhausted),
        };
        let candidates = vec![
            candidate(ref_of("q", "other"), vec![quota_entry("one", 400_000_000.0)]),
            candidate(ref_of("p", "small"), vec![quota_entry("one", 1.0)]),
            candidate(ref_of("p", "small"), vec![quota_entry("one", 400_000_000.0)]),
        ];
        assert_eq!(quota_model_switch(&current, &arena, &candidates, true).unwrap().model, ref_of("p", "small"));
        assert!(quota_model_switch(&current, &arena, &candidates, false).is_none(), "flag off: today's split");
    }

    /// HO-36: an unreadable quota is not exhaustion, and without a schedule nothing is known to be
    /// exhausted, so neither triggers a model change.
    #[test]
    fn quota_switch_needs_known_exhaustion() {
        let catalog = models(&[("p", &["big", "small"])]);
        let accounts = [credential("p", "one", true)];
        let health = health::Health::default();
        let current = ref_of("p", "big");
        let candidates = vec![candidate(ref_of("p", "small"), vec![quota_entry("one", 500_000_000.0)])];
        let unknown = plan(vec![crate::scheduler::ScheduleEntry::new("one")]);
        let arena = Arena {
            catalog: &catalog,
            accounts: &accounts,
            health: &health,
            now_ms: NOW,
            current_account: Some("one"),
            schedule: Some(&unknown),
        };
        assert!(quota_model_switch(&current, &arena, &candidates, true).is_none(), "unknown quota is not exhaustion");
        let no_schedule = Arena { schedule: None, ..arena };
        assert!(quota_model_switch(&current, &no_schedule, &candidates, true).is_none());
    }

    /// HO-36: a switch is visible in the transcript, not only in the log.
    #[tokio::test]
    async fn a_quota_switch_is_announced_in_the_transcript() {
        let db = rally_storage::Database::memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global', '/', 0, 0, '[]');
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('ses_a', 'global', 's', '/a', 'v', 0, 0);",
            )
        })
        .unwrap();
        let bus = Bus::new(db.clone());
        log_quota_switch(&bus, "ses_a", &ref_of("p", "big"), &ref_of("p", "small")).unwrap();
        let messages = db.session_messages("ses_a").unwrap();
        let text = match &messages[0].1 {
            rally_schema::Message::Synthetic { text, .. } => text.clone(),
            other => panic!("{other:?}"),
        };
        assert!(text.contains("p/big") && text.contains("p/small"), "{text}");
    }
}
