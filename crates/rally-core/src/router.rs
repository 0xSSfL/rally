//! Opt-in provider fallback router.
//!
//! When a step fails for a configured reason (a rate limit, an exhausted account, a bad key, an
//! overloaded provider, …), the router advances to the next entry of a user-declared chain and the
//! runner re-runs the step with that model/credential, continuing the turn. Everything here is inert
//! unless `router.enabled` is true and the chain is non-empty in `<config>/cli.json`.
//!
//! The error taxonomy is the one already computed by `rally-ai` (`ErrorKind`) and `errors::from_ai`
//! (`SessionError.kind`); this module only maps it to the small set of reasons a user can opt into.

use std::collections::HashSet;

use rally_ai::credentials::CredentialStore;
use rally_schema::event::SessionEvent;
use rally_schema::types::{Metadata, ModelRef, SessionError};
use serde_json::{Map, Value};

use crate::bus::Bus;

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

/// One chain entry: `provider/model` or `provider/label/model`, where `label` names a credential.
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

    /// What the user sees in the switch notice.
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

#[derive(Debug, Clone)]
pub struct Config {
    pub enabled: bool,
    pub chain: Vec<Target>,
    pub on: Vec<Reason>,
}

impl Default for Config {
    fn default() -> Self {
        Config { enabled: false, chain: Vec::new(), on: Vec::new() }
    }
}

impl Config {
    /// Decode the `router` sub-object of a decoded `cli.json`. Absent/invalid values disable it.
    pub fn from_value(value: Option<&Value>) -> Config {
        let Some(object) = value.and_then(Value::as_object) else { return Config::default() };
        let enabled = object.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        let chain = object
            .get("chain")
            .and_then(Value::as_array)
            .map(|entries| entries.iter().filter_map(|v| v.as_str().and_then(Target::parse)).collect())
            .unwrap_or_default();
        let on = match object.get("on").and_then(Value::as_array) {
            Some(values) => values.iter().filter_map(|v| v.as_str().and_then(|s| s.parse().ok())).collect(),
            None => vec![Reason::RateLimit, Reason::Auth, Reason::Overloaded, Reason::Unreachable, Reason::Timeout],
        };
        Config { enabled, chain, on }
    }

    /// Load `router` from the global `cli.json` (and `OPENCODE_CLI_CONFIG_CONTENT`).
    pub fn load(global: &rally_util::Global) -> Config {
        let file = global.config.join("cli.json");
        let mut raw = std::fs::read_to_string(&file).ok().and_then(|t| rally_config::cli::migrate::parse_jsonc(&t));
        if let Some(extra) = std::env::var("OPENCODE_CLI_CONFIG_CONTENT")
            .ok()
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

    pub fn is_active(&self) -> bool {
        self.enabled && !self.chain.is_empty() && !self.on.is_empty()
    }

    fn triggers(&self, reason: Reason) -> bool {
        self.is_active() && reason.switchable() && self.on.contains(&reason)
    }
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
    /// Not a configured reason (or this reason already failed here): use the normal retry path.
    No,
    /// Advance to this target and re-run the step.
    To(Target),
    /// Every chain entry has been tried: fail with the original error plus a note.
    Exhausted,
}

/// Turn-scoped router state. Created once per drain, so no entry is used twice in a turn.
pub struct Router {
    config: Config,
    /// The model currently in effect (`None` = the user's explicit model). Set on the first step and
    /// updated on each switch; applied to every step's context load so the whole turn stays on it.
    model: Option<ModelRef>,
    /// Targets already used, including the user's original model. Keys are (provider, model, label).
    tried: HashSet<(String, String, Option<String>)>,
    /// Reasons already handled for the current target, to ignore duplicate failure events.
    failed_here: HashSet<Reason>,
}

impl Router {
    pub fn new(config: Config) -> Router {
        Router { config, model: None, tried: HashSet::new(), failed_here: HashSet::new() }
    }

    pub fn is_active(&self) -> bool {
        self.config.is_active()
    }

    /// The effective model override, if the router has switched (or is configured to apply one).
    pub fn model(&self) -> Option<&ModelRef> {
        self.config.is_active().then_some(self.model.as_ref()).flatten()
    }

    /// Record the turn's starting model. No-op once a switch has happened or when disabled.
    pub fn set_model(&mut self, model: ModelRef) {
        if self.config.is_active() && self.model.is_none() {
            self.tried.insert((model.provider_id.clone(), model.id.clone(), None));
            self.model = Some(model);
        }
    }

    /// Decide what a failure of `reason` means. Each chain entry is used at most once per turn.
    pub fn on_failure(&mut self, reason: Reason) -> Switch {
        if !self.config.triggers(reason) || !self.failed_here.insert(reason) {
            return Switch::No;
        }
        for target in &self.config.chain {
            let key = target.key();
            if self.tried.insert(key) {
                self.model = Some(target.model_ref());
                self.failed_here.clear();
                return Switch::To(target.clone());
            }
        }
        Switch::Exhausted
    }

    /// The original error, annotated when the whole chain was tried.
    pub fn exhausted(&self, error: &SessionError, reason: Reason) -> SessionError {
        SessionError {
            message: format!(
                "{} (provider router tried all {} fallback entries for {})",
                error.message,
                self.config.chain.len(),
                reason.as_str()
            ),
            ..error.clone()
        }
    }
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

/// Emit the transcript notice that makes a switch visible to the user.
pub fn notice(bus: &Bus, session_id: &str, from: Option<&ModelRef>, to: &Target, reason: Reason, error: &SessionError) -> anyhow::Result<()> {
    let name = |m: Option<&ModelRef>| m.map(|m| format!("{}/{}", m.provider_id, m.id)).unwrap_or_else(|| "the current model".into());
    let mut metadata = Metadata::new();
    metadata.insert("router".into(), serde_json::json!({
        "from": from.map(|m| format!("{}/{}", m.provider_id, m.id)),
        "to": to.display(),
        "reason": reason.as_str(),
        "error": error.kind,
    }));
    bus.commit_one(SessionEvent::Synthetic {
        session_id: session_id.into(),
        text: format!("Provider router switched from {} to {} because `{}` ({}).", name(from), to.display(), reason.as_str(), error.kind),
        description: Some("provider router".into()),
        metadata: Some(metadata),
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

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
    fn config_is_opt_in() {
        assert!(!Config::from_value(None).is_active());
        assert!(!config(false, &["a/b"], &["rate_limit"]).is_active());
        assert!(!config(true, &[], &["rate_limit"]).is_active());
        assert!(!config(true, &["a/b"], &[]).is_active());
        assert!(!config(true, &["a/b"], &["rate_limit"]).on.is_empty());
        assert_eq!(Reason::from_str("quota"), Ok(Reason::RateLimit));
        assert!(Reason::from_str("other").is_err());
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
        use rally_ai::credentials::CredentialValue;

        let store = MemoryCredentialStore::new();
        let mut add = |integration: &str, label: &str| {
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
}
