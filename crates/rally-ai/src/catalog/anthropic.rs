//! Anthropic 5.6 catalog defaults: models.dev is the catalog source, so until it carries the 5.6
//! generation this plugin seeds Opus/Sonnet 5.6 under the `anthropic` provider (cloning the 5.5
//! sibling's capabilities, variants and package when present) and pins the known list pricing and
//! 1M context on any 5.6 entry the catalog already defines. Only the first-party `anthropic`
//! provider is touched: gateways carrying the same model ids keep their own pricing.
//!
//! Fable 5.2 ($8/$40) is seeded the same way: the version is verified in the workspace research
//! (`CLAUDE-LINKS-EVAL.md`, Anthropic pricing page) and the `claude-fable-5-1` naming pattern is
//! already in the catalog snapshot, so `claude-fable-5-2` follows it.

use super::registry::{CatalogPlugin, ProviderEditor};
use super::types::{Cost, ModelInfo, ModelStatus};
use super::variant;

pub const PROVIDER_ID: &str = "anthropic";
pub const CONTEXT: i64 = 1_000_000;

/// `(model id, display name, family, input $/MTok, output $/MTok, cache-read $/MTok, predecessor
/// cloned when seeding)`. Cache-read prices are Anthropic's published ~0.05x list rates.
pub const PRICING: &[(&str, &str, &str, f64, f64, f64, &str)] = &[
    ("claude-opus-5-6", "Claude Opus 5.6", "claude-opus", 4.0, 20.0, 0.20, "claude-opus-5-5"),
    ("claude-sonnet-5-6", "Claude Sonnet 5.6", "claude-sonnet", 2.0, 10.0, 0.10, "claude-sonnet-5-5"),
    ("claude-fable-5-2", "Claude Fable 5.2", "claude-fable", 8.0, 40.0, 0.20, "claude-fable-5-1"),
];

fn apply(model: &mut ModelInfo, name: &str, family: &str, input: f64, output: f64, cache_read: f64) {
    model.name = name.to_string();
    if model.family.is_none() {
        model.family = Some(family.to_string());
    }
    model.limit.context = model.limit.context.max(CONTEXT);
    model.limit.input = Some(model.limit.input.unwrap_or(CONTEXT).max(CONTEXT));
    match model.cost.iter_mut().find(|c| c.tier.is_none()) {
        // Keep cache-write prices and context tiers the catalog supplied; pin the list price.
        Some(base) => {
            base.input = input;
            base.output = output;
            base.cache.read = cache_read;
        }
        None => model.cost.insert(
            0,
            // Cache-write price unknown (-1 sentinel), not a known $0: Anthropic charges for writes.
            Cost { tier: None, input, output, cache: super::types::CostCache { read: cache_read, write: -1.0 } },
        ),
    }
}

/// Seeds/pins the Anthropic 5.6 generation. Runs after models.dev and before configured providers,
/// so explicit user config still wins over these defaults.
pub struct AnthropicModels;

impl CatalogPlugin for AnthropicModels {
    fn providers(&mut self, editor: &mut ProviderEditor) {
        let Some(record) = editor.get(PROVIDER_ID) else { return };
        let package = record.provider.package.clone();
        // Clone sources are read before any write so seeding cannot chain off a seeded entry.
        let siblings: Vec<Option<ModelInfo>> =
            PRICING.iter().map(|(.., predecessor)| record.models.get(*predecessor).cloned()).collect();
        for ((id, name, family, input, output, cache_read, _), sibling) in PRICING.iter().zip(siblings) {
            if editor.get(PROVIDER_ID).is_some_and(|r| r.models.contains_key(*id)) {
                editor.update_model(PROVIDER_ID, id, |model| apply(model, name, family, *input, *output, *cache_read));
            } else {
                editor.update_model(PROVIDER_ID, id, |model| {
                    if let Some(sibling) = &sibling {
                        let released = sibling.time.released;
                        *model = sibling.clone();
                        // Order just after the predecessor; the real release date is not known here.
                        model.time.released = released + 1.0;
                    }
                    // A sibling may rely on the provider package; spell it out so effort
                    // variants resolve for the seeded entry.
                    if model.package.is_none() && !package.is_empty() {
                        model.package = Some(package.clone());
                    }
                    model.id = id.to_string();
                    model.model_id = id.to_string();
                    model.status = ModelStatus::Active;
                    model.enabled = true;
                    if model.variants.is_empty() {
                        model.variants = variant::resolve_default(model);
                    }
                    apply(model, name, family, *input, *output, *cache_read);
                });
            }
        }
    }
}
