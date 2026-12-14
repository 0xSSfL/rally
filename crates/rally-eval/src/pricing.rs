//! Benchmark-scoped pricing: an itemised price list with provenance, a
//! clearly-labelled API-equivalent estimate, and the gate that keeps that
//! estimate from passing for a charge on a subscription route.
//!
//! rally's own recorded cost is never replaced here. The estimate answers a
//! different question ("what would these tokens cost at these list prices?"),
//! and the result report keeps the two numbers in separate fields.
//!
//! Rules this module enforces:
//!
//! - Every token class is priced separately. `input` is *non-cached* input
//!   (rally's own token semantics), so cache-write tokens are charged at the
//!   cache-write price and never again at the input price.
//! - A missing price for a token class that was actually used makes the
//!   estimate **unknown**, never zero.
//! - Tiers (for example a larger-context surcharge) exist only when the
//!   manifest declares them, each with its own provenance and explicit
//!   multipliers. Nothing is applied silently.
//! - A live run whose manifest basis is API-equivalent on a subscription route
//!   is refused unless the manifest explicitly keeps the estimate and accepts
//!   that the actual charge is not known.

use std::path::Path;

use anyhow::bail;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::result::TokenCounts;

/// What a price list means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PricingBasis {
    /// Published API list prices applied to tokens. An estimate, never the bill.
    ApiEquivalent,
    /// The provider's own tariff for the route the run uses.
    ProviderCharged,
}

impl PricingBasis {
    pub fn as_str(&self) -> &'static str {
        match self {
            PricingBasis::ApiEquivalent => "api_equivalent",
            PricingBasis::ProviderCharged => "provider_charged",
        }
    }
}

/// Where a price list comes from and what it describes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceProvenance {
    /// The page the prices were read from.
    pub source_url: String,
    /// The route the prices describe, in words (for example "OpenAI API,
    /// direct" or "ChatGPT/Codex subscription").
    pub route: String,
    /// When the prices were read (ISO 8601 date).
    pub date: String,
    /// Whether the list is API-equivalent or the provider's actual tariff.
    pub basis: PricingBasis,
}

impl PriceProvenance {
    pub fn validate(&self, what: &str) -> anyhow::Result<()> {
        if self.source_url.trim().is_empty() {
            bail!("{what} provenance needs a source_url");
        }
        if self.route.trim().is_empty() {
            bail!("{what} provenance needs the route it describes");
        }
        if self.date.trim().is_empty() {
            bail!("{what} provenance needs the date the prices were read");
        }
        Ok(())
    }
}

/// A declared prompt-size tier. No tier exists unless the manifest lists it,
/// and every multiplier is explicit: nothing is inferred from a threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PriceTier {
    /// Applies to a request whose prompt tokens (`input + cache_read +
    /// cache_write`) are strictly greater than this.
    pub above_prompt_tokens: u64,
    pub input_multiplier: f64,
    pub output_multiplier: f64,
    pub cache_read_multiplier: f64,
    pub cache_write_multiplier: f64,
    /// Why the tier exists and where it is documented. A tier without a source
    /// is a silent price change.
    pub provenance: PriceProvenance,
}

/// USD per million tokens, itemised. `input` and `output` are required; a
/// cache price is optional, and its absence matters only when that cache
/// direction was used.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pricing {
    pub input: f64,
    pub output: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<f64>,
    /// Declared tiers. Evaluated per request; the highest matching threshold
    /// applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<PriceTier>,
    /// Where the base list comes from.
    pub provenance: PriceProvenance,
    /// Keep the API-equivalent estimate on a subscription route. The result
    /// then records that the actual charge is not known.
    #[serde(default)]
    pub allow_api_equivalent_estimate: bool,
}

impl Pricing {
    pub fn validate(&self) -> anyhow::Result<()> {
        for (name, price) in [
            ("input", Some(self.input)),
            ("output", Some(self.output)),
            ("cache_read", self.cache_read),
            ("cache_write", self.cache_write),
        ] {
            if let Some(price) = price
                && (!price.is_finite() || price < 0.0)
            {
                bail!("pricing {name} must be a finite, non-negative USD/M price ({price})");
            }
        }
        self.provenance.validate("pricing")?;
        let mut thresholds = std::collections::BTreeSet::new();
        for tier in &self.tiers {
            if tier.above_prompt_tokens == 0 {
                bail!("a price tier needs a positive above_prompt_tokens");
            }
            if !thresholds.insert(tier.above_prompt_tokens) {
                bail!(
                    "two price tiers share the threshold {}",
                    tier.above_prompt_tokens
                );
            }
            for (name, multiplier) in [
                ("input_multiplier", tier.input_multiplier),
                ("output_multiplier", tier.output_multiplier),
                ("cache_read_multiplier", tier.cache_read_multiplier),
                ("cache_write_multiplier", tier.cache_write_multiplier),
            ] {
                if !multiplier.is_finite() || multiplier <= 0.0 {
                    bail!(
                        "price tier {} {name} must be a positive finite multiplier ({multiplier})",
                        tier.above_prompt_tokens
                    );
                }
            }
            tier.provenance
                .validate(&format!("price tier {}", tier.above_prompt_tokens))?;
        }
        Ok(())
    }

    /// The tier that applies to one request's prompt size, if any.
    pub fn tier_for(&self, prompt_tokens: u64) -> Option<&PriceTier> {
        self.tiers
            .iter()
            .filter(|tier| prompt_tokens > tier.above_prompt_tokens)
            .max_by_key(|tier| tier.above_prompt_tokens)
    }
}

/// The arithmetic outcome: a number, or the named reason there is none.
#[derive(Debug, Clone, PartialEq)]
pub enum CostEstimate {
    Known(f64),
    Unknown(String),
}

impl CostEstimate {
    pub fn known(&self) -> Option<f64> {
        match self {
            CostEstimate::Known(value) => Some(*value),
            CostEstimate::Unknown(_) => None,
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            CostEstimate::Known(_) => None,
            CostEstimate::Unknown(reason) => Some(reason),
        }
    }
}

fn per_million(tokens: u64, price: f64) -> f64 {
    tokens as f64 * price / 1_000_000.0
}

/// One request's estimate, applying the tier this request's prompt size selects.
///
/// `input` is non-cached input and `cache_write` is disjoint from it (rally's
/// token semantics), so each token class is counted exactly once:
/// `input·P_in + cache_read·P_read + cache_write·P_write + (output+reasoning)·P_out`.
pub fn estimate_request(pricing: &Pricing, tokens: &TokenCounts) -> CostEstimate {
    let tier = pricing.tier_for(tokens.prompt());
    let (input_multiplier, output_multiplier, read_multiplier, write_multiplier) = match tier {
        Some(tier) => (
            tier.input_multiplier,
            tier.output_multiplier,
            tier.cache_read_multiplier,
            tier.cache_write_multiplier,
        ),
        None => (1.0, 1.0, 1.0, 1.0),
    };
    if tokens.cache_read > 0 && pricing.cache_read.is_none() {
        return CostEstimate::Unknown(
            "cache-read tokens were used but the manifest declares no cache_read price".into(),
        );
    }
    if tokens.cache_write > 0 && pricing.cache_write.is_none() {
        return CostEstimate::Unknown(
            "cache-write tokens were used but the manifest declares no cache_write price".into(),
        );
    }
    let cost = per_million(tokens.input, pricing.input * input_multiplier)
        + per_million(
            tokens.cache_read,
            pricing.cache_read.unwrap_or(0.0) * read_multiplier,
        )
        + per_million(
            tokens.cache_write,
            pricing.cache_write.unwrap_or(0.0) * write_multiplier,
        )
        + per_million(
            tokens.output + tokens.reasoning,
            pricing.output * output_multiplier,
        );
    if !cost.is_finite() {
        return CostEstimate::Unknown(format!("the estimate is not a finite number ({cost})"));
    }
    CostEstimate::Known(cost)
}

/// The estimate over every request of a run. One request with an unknown price
/// makes the whole estimate unknown: a partial sum would understate the cost.
pub fn estimate_requests(pricing: &Pricing, requests: &[TokenCounts]) -> CostEstimate {
    if requests.is_empty() {
        return CostEstimate::Unknown("no step events: nothing to price".into());
    }
    let mut total = 0.0;
    for tokens in requests {
        match estimate_request(pricing, tokens) {
            CostEstimate::Known(value) => total += value,
            CostEstimate::Unknown(reason) => return CostEstimate::Unknown(reason),
        }
    }
    CostEstimate::Known(total)
}

/// The resolved route of a model, as far as the local configuration shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    /// A subscription-backed route (the ChatGPT/Codex backend): it does not
    /// bill per token, and the catalog reports no cost for it.
    Subscription,
    /// A metered API route.
    Api,
    /// Not determinable from the configuration present.
    Unknown,
}

impl RouteKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            RouteKind::Subscription => "subscription",
            RouteKind::Api => "api",
            RouteKind::Unknown => "unknown",
        }
    }
}

/// Classify the route from rally's provider entry. Subscription markers are
/// the ChatGPT backend host and the `chatgpt-account-id` header; nothing else
/// is guessed.
pub fn classify_provider(provider: Option<&Value>) -> RouteKind {
    let Some(provider) = provider else {
        return RouteKind::Unknown;
    };
    let base = provider
        .pointer("/settings/baseURL")
        .or_else(|| provider.pointer("/options/baseURL"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let headers = provider
        .pointer("/settings/headers")
        .or_else(|| provider.pointer("/options/headers"));
    let account_header = headers.is_some_and(|headers| headers.get("chatgpt-account-id").is_some());
    let host = host_of(base);
    if account_header
        || host.is_some_and(|host| host == "chatgpt.com" || host.ends_with(".chatgpt.com"))
    {
        return RouteKind::Subscription;
    }
    if host == Some("api.openai.com") {
        return RouteKind::Api;
    }
    RouteKind::Unknown
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then_some(host)
}

/// Read rally's own config from `dir` and classify `provider_id`'s route.
/// This is a local file inspection: no model request is made.
pub fn detect_route(dir: &Path, provider_id: &str) -> RouteKind {
    let Some(config) = read_config(dir) else {
        return RouteKind::Unknown;
    };
    let provider = config
        .get("provider")
        .and_then(|providers| providers.get(provider_id))
        .or_else(|| {
            config
                .get("providers")
                .and_then(|providers| providers.get(provider_id))
        });
    classify_provider(provider)
}

fn read_config(dir: &Path) -> Option<Value> {
    // Merged view of every config file rally itself reads for providers. `providers.json` is where a
    // pre-rename rally keeps them, so ignoring it made a subscription route look `unknown` and a
    // recorded number get labelled an actual charge. Later files fill in providers the earlier ones
    // do not define; nothing is overwritten and no file is written.
    let mut merged = serde_json::Map::new();
    for name in [
        "rally.json",
        "rally.jsonc",
        "opencode.json",
        "opencode.jsonc",
        "providers.json",
    ] {
        let path = dir.join(name);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&strip_jsonc_comments(&text)) else {
            continue;
        };
        for key in ["provider", "providers"] {
            let Some(map) = value.get(key).and_then(Value::as_object) else {
                continue;
            };
            let entry = merged.entry(key.to_string()).or_insert_with(|| Value::Object(Default::default()));
            if let Some(out) = entry.as_object_mut() {
                for (id, provider) in map {
                    out.entry(id.clone()).or_insert_with(|| provider.clone());
                }
            }
        }
    }
    (!merged.is_empty()).then(|| Value::Object(merged))
}

/// Remove `//` and `/* */` comments outside strings so a `.jsonc` config parses
/// as JSON. Trailing commas are not removed.
fn strip_jsonc_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                while chars.peek().is_some_and(|c| *c != '\n') {
                    chars.next();
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = '\0';
                for c in chars.by_ref() {
                    if previous == '*' && c == '/' {
                        break;
                    }
                    previous = c;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// The live-mode pricing gate.
///
/// - No price list at all is refused: the cost reservation would be unknown,
///   and unknown is not zero.
/// - An API-equivalent list on a subscription route is refused unless the
///   manifest keeps the estimate on purpose (`allow_api_equivalent_estimate`),
///   because the API price is not what the subscription charges.
pub fn check_live_pricing(pricing: Option<&Pricing>, route: RouteKind) -> anyhow::Result<()> {
    let Some(pricing) = pricing else {
        bail!(
            "refusing a live run without a manifest price list: the cost reservation would be unknown, and unknown is not zero"
        );
    };
    if pricing.provenance.basis == PricingBasis::ApiEquivalent
        && route == RouteKind::Subscription
        && !pricing.allow_api_equivalent_estimate
    {
        bail!(
            "refusing a live run on a subscription route with API-equivalent pricing ({}): the API list price is not the actual charge. Set allow_api_equivalent_estimate: true to keep an API-equivalent estimate and record the actual charge as not known, or declare provider-charged pricing.",
            pricing.provenance.route
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provenance(basis: PricingBasis) -> PriceProvenance {
        PriceProvenance {
            source_url: "https://platform.openai.com/docs/pricing".into(),
            route: "OpenAI API, direct".into(),
            date: "2026-12-12".into(),
            basis,
        }
    }

    fn pricing() -> Pricing {
        Pricing {
            input: 2.0,
            output: 10.0,
            cache_read: Some(0.1),
            cache_write: Some(2.5),
            tiers: vec![],
            provenance: provenance(PricingBasis::ApiEquivalent),
            allow_api_equivalent_estimate: false,
        }
    }

    fn tokens(input: u64, output: u64, cache_read: u64, cache_write: u64) -> TokenCounts {
        TokenCounts {
            input,
            output,
            reasoning: 0,
            cache_read,
            cache_write,
        }
    }

    #[test]
    fn cache_write_tokens_are_charged_once_at_the_write_price() {
        // One million cache-write tokens: exactly the write price, not the input price.
        let estimate = estimate_request(&pricing(), &tokens(0, 0, 0, 1_000_000));
        assert_eq!(estimate, CostEstimate::Known(2.5));
        // Input and cache write are disjoint classes: 2.0 + 2.5, never 2.5 twice.
        let estimate = estimate_request(&pricing(), &tokens(1_000_000, 0, 0, 1_000_000));
        assert_eq!(estimate, CostEstimate::Known(4.5));
    }

    #[test]
    fn cache_read_tokens_use_the_read_price() {
        let estimate = estimate_request(&pricing(), &tokens(0, 0, 1_000_000, 0));
        assert_eq!(estimate, CostEstimate::Known(0.1));
    }

    #[test]
    fn a_missing_cache_price_is_unknown_only_when_that_cache_was_used() {
        let mut p = pricing();
        p.cache_write = None;
        assert_eq!(
            estimate_request(&p, &tokens(1_000_000, 0, 0, 0)),
            CostEstimate::Known(2.0)
        );
        let estimate = estimate_request(&p, &tokens(0, 0, 0, 10));
        assert!(estimate.known().is_none());
        assert!(estimate.reason().unwrap().contains("cache_write"));
    }

    #[test]
    fn a_declared_tier_applies_above_its_threshold() {
        let mut p = pricing();
        p.tiers = vec![PriceTier {
            above_prompt_tokens: 272_000,
            input_multiplier: 2.0,
            output_multiplier: 1.5,
            cache_read_multiplier: 2.0,
            cache_write_multiplier: 2.0,
            provenance: provenance(PricingBasis::ApiEquivalent),
        }];
        // At the threshold exactly: base prices.
        let at = estimate_request(&p, &tokens(272_000, 0, 0, 0));
        assert_eq!(at, CostEstimate::Known(0.544));
        // One token over: input doubles.
        let above = estimate_request(&p, &tokens(272_001, 0, 0, 0));
        assert!((above.known().unwrap() - 1.088004).abs() < 1e-12);
        // Output multiplies by 1.5.
        let output = estimate_request(&p, &tokens(272_001, 1_000_000, 0, 0));
        assert!((output.known().unwrap() - (1.088004 + 15.0)).abs() < 1e-9);
        // Cache rates follow their own declared multiplier (2.0 here), not the input one implicitly.
        let cached = estimate_request(&p, &tokens(272_001, 0, 1_000_000, 0));
        assert!((cached.known().unwrap() - (1.088004 + 0.2)).abs() < 1e-9);
    }

    #[test]
    fn no_tier_is_applied_unless_the_manifest_declares_it() {
        // The same huge prompt without a declared tier stays at base prices:
        // no hidden >272K rule, no Fast/Batch multiplier.
        let estimate = estimate_request(&pricing(), &tokens(1_000_000, 1_000_000, 0, 0));
        assert_eq!(estimate, CostEstimate::Known(12.0));
    }

    #[test]
    fn a_tier_without_provenance_is_refused() {
        let json = serde_json::json!({
            "above_prompt_tokens": 272000,
            "input_multiplier": 2.0, "output_multiplier": 1.5,
            "cache_read_multiplier": 2.0, "cache_write_multiplier": 2.0
        });
        assert!(serde_json::from_value::<PriceTier>(json).is_err());
    }

    #[test]
    fn pricing_validation_names_the_bad_field() {
        let mut p = pricing();
        p.input = -1.0;
        assert!(p.validate().unwrap_err().to_string().contains("input"));
        let mut p = pricing();
        p.provenance.source_url = String::new();
        assert!(p.validate().unwrap_err().to_string().contains("source_url"));
        let mut p = pricing();
        p.tiers = vec![
            PriceTier {
                above_prompt_tokens: 10,
                input_multiplier: 2.0,
                output_multiplier: 2.0,
                cache_read_multiplier: 2.0,
                cache_write_multiplier: 2.0,
                provenance: provenance(PricingBasis::ApiEquivalent),
            },
            PriceTier {
                above_prompt_tokens: 10,
                input_multiplier: 2.0,
                output_multiplier: 2.0,
                cache_read_multiplier: 2.0,
                cache_write_multiplier: 2.0,
                provenance: provenance(PricingBasis::ApiEquivalent),
            },
        ];
        assert!(
            p.validate()
                .unwrap_err()
                .to_string()
                .contains("share the threshold")
        );
    }

    #[test]
    fn a_request_with_an_unknown_price_makes_the_run_unknown() {
        let mut p = pricing();
        p.cache_read = None;
        let estimate = estimate_requests(&p, &[tokens(1, 0, 0, 0), tokens(0, 0, 5, 0)]);
        assert!(
            estimate.known().is_none(),
            "partial sum must not be returned"
        );
        assert_eq!(
            estimate_requests(&pricing(), &[]),
            CostEstimate::Unknown("no step events: nothing to price".into())
        );
    }

    #[test]
    fn a_subscription_route_is_detected_from_the_config_markers() {
        let subscription = serde_json::json!({
            "settings": {
                "baseURL": "https://chatgpt.com/backend-api/codex",
                "headers": {"chatgpt-account-id": "acct"}
            }
        });
        assert_eq!(
            classify_provider(Some(&subscription)),
            RouteKind::Subscription
        );
        let host_only =
            serde_json::json!({"settings": {"baseURL": "https://chatgpt.com/backend-api/codex"}});
        assert_eq!(classify_provider(Some(&host_only)), RouteKind::Subscription);
        let header_only =
            serde_json::json!({"options": {"headers": {"chatgpt-account-id": "acct"}}});
        assert_eq!(
            classify_provider(Some(&header_only)),
            RouteKind::Subscription
        );
        let api = serde_json::json!({"settings": {"baseURL": "https://api.openai.com/v1"}});
        assert_eq!(classify_provider(Some(&api)), RouteKind::Api);
        assert_eq!(classify_provider(None), RouteKind::Unknown);
    }

    #[test]
    fn the_route_is_read_from_rally_json() {
        let dir = crate::scratch::ScratchDir::create("rally-eval-route").unwrap();
        std::fs::write(
            dir.path().join("rally.json"),
            serde_json::json!({
                "model": "openai/gpt-6.2-sol",
                "provider": {"openai": {
                    "npm": "@opencode/ai/providers/openai/responses",
                    "settings": {"baseURL": "https://chatgpt.com/backend-api/codex"}
                }}
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(detect_route(dir.path(), "openai"), RouteKind::Subscription);
        assert_eq!(detect_route(dir.path(), "other"), RouteKind::Unknown);
    }

    #[test]
    fn a_provider_declared_only_in_providers_json_is_classified() {
        // A pre-rename rally keeps providers in `providers.json`; ignoring it made the subscription
        // route `unknown` and labelled a recorded number an actual charge in the live pilot.
        let dir = crate::scratch::ScratchDir::create("rally-eval-route-providers").unwrap();
        std::fs::write(
            dir.path().join("providers.json"),
            serde_json::json!({
                "providers": {"openai": {
                    "settings": {"baseURL": "https://chatgpt.com/backend-api/codex"}
                }}
            })
            .to_string(),
        )
        .unwrap();
        assert_eq!(detect_route(dir.path(), "openai"), RouteKind::Subscription);
        // A file that defines nothing provider-shaped is not a conflict with one that does.
        std::fs::write(dir.path().join("rally.json"), r#"{"model": "openai/gpt-6.2-sol"}"#).unwrap();
        assert_eq!(detect_route(dir.path(), "openai"), RouteKind::Subscription);
    }

    #[test]
    fn jsonc_comments_are_ignored_but_strings_are_not() {
        let text = r#"{
            // a line comment
            "url": "https://example.com/a//b",
            /* a block comment */
            "n": 1
        }"#;
        let value: Value = serde_json::from_str(&strip_jsonc_comments(text)).unwrap();
        assert_eq!(value["url"], "https://example.com/a//b");
    }

    #[test]
    fn api_equivalent_pricing_on_a_subscription_route_needs_an_explicit_opt_in() {
        let p = pricing();
        let err = check_live_pricing(Some(&p), RouteKind::Subscription)
            .unwrap_err()
            .to_string();
        assert!(err.contains("subscription route"), "{err}");
        assert!(err.contains("allow_api_equivalent_estimate"), "{err}");
        // The estimate is allowed on purpose, with the caveat recorded by the caller.
        let mut allowed = pricing();
        allowed.allow_api_equivalent_estimate = true;
        assert!(check_live_pricing(Some(&allowed), RouteKind::Subscription).is_ok());
        // An API route or an unknown route is not the subscription case.
        assert!(check_live_pricing(Some(&p), RouteKind::Api).is_ok());
        assert!(check_live_pricing(Some(&p), RouteKind::Unknown).is_ok());
        // Provider-charged pricing describes the route's own tariff.
        let mut charged = pricing();
        charged.provenance.basis = PricingBasis::ProviderCharged;
        assert!(check_live_pricing(Some(&charged), RouteKind::Subscription).is_ok());
    }

    #[test]
    fn a_live_run_without_a_price_list_is_refused() {
        let err = check_live_pricing(None, RouteKind::Api)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown is not zero"), "{err}");
    }
}
