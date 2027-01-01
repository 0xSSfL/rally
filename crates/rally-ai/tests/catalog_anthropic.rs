//! Anthropic 5.6 catalog defaults (`catalog::anthropic`): seeded Opus/Sonnet 5.6 with list
//! pricing and 1M context, pricing pinned on catalog-defined entries, Fable 5.2 seeded.

use rally_ai::catalog::anthropic::AnthropicModels;
use rally_ai::catalog::registry::{Access, Catalog, CatalogPlugin, ProviderEditor};
use rally_ai::catalog::types::{Cost, CostCache, ModelInfo};

struct Seed(fn(&mut ProviderEditor));

impl CatalogPlugin for Seed {
    fn providers(&mut self, editor: &mut ProviderEditor) {
        (self.0)(editor)
    }
}

fn build(seed: fn(&mut ProviderEditor)) -> Catalog {
    let mut plugins: Vec<Box<dyn CatalogPlugin>> = vec![Box::new(Seed(seed)), Box::new(AnthropicModels)];
    Catalog::build(&mut plugins, &Access::new())
}

fn anthropic_with_5_5(editor: &mut ProviderEditor) {
    editor.update("anthropic", |p| p.package = "@opencode/ai/providers/anthropic".into());
    for id in ["claude-opus-5-5", "claude-sonnet-5-5"] {
        editor.update_model("anthropic", id, |m| {
            m.limit.context = 500_000;
            m.limit.output = 64_000;
            m.time.released = 1_000.0;
            m.cost = vec![Cost { tier: None, input: 9.0, output: 9.0, cache: CostCache { read: 0.5, write: 1.0 } }];
        });
    }
}

#[test]
fn seeds_opus_and_sonnet_5_6_from_5_5_siblings() {
    let catalog = build(anthropic_with_5_5);
    let opus = catalog.model("anthropic", "claude-opus-5-6").unwrap();
    assert_eq!(opus.name, "Claude Opus 5.6");
    assert_eq!(opus.model_id, "claude-opus-5-6");
    assert_eq!((opus.cost[0].input, opus.cost[0].output), (4.0, 20.0));
    assert_eq!(opus.cost[0].cache.read, 0.20, "published cache-read price");
    assert_eq!(opus.cost[0].cache.write, 1.0, "sibling cache-write pricing is kept");
    assert_eq!(opus.limit.context, 1_000_000);
    assert_eq!(opus.limit.input, Some(1_000_000));
    assert_eq!(opus.limit.output, 64_000, "output limit comes from the sibling");
    assert!(opus.enabled);
    assert!(!opus.variants.is_empty(), "effort variants are cloned/resolved");
    let sonnet = catalog.model("anthropic", "claude-sonnet-5-6").unwrap();
    assert_eq!((sonnet.cost[0].input, sonnet.cost[0].output), (2.0, 10.0));
    assert_eq!(sonnet.limit.context, 1_000_000);
    // Fable 5.2 has no sibling in this fixture and is seeded from defaults.
    let fable = catalog.model("anthropic", "claude-fable-5-2").unwrap();
    assert_eq!((fable.cost[0].input, fable.cost[0].output), (8.0, 40.0));
    assert_eq!(fable.limit.context, 1_000_000);
}

#[test]
fn pins_pricing_and_context_on_catalog_defined_entries() {
    let catalog = build(|editor| {
        editor.update("anthropic", |p| p.package = "@opencode/ai/providers/anthropic".into());
        // A stale models.dev entry: wrong price, small context, real cache pricing to preserve.
        editor.update_model("anthropic", "claude-fable-5-2", |m: &mut ModelInfo| {
            m.limit.context = 200_000;
            m.cost = vec![Cost { tier: None, input: 1.0, output: 1.0, cache: CostCache { read: 0.8, write: 2.0 } }];
        });
        // A gateway carrying the same id keeps its own pricing.
        editor.update("gateway", |p| p.package = "@opencode/ai/providers/anthropic-compatible".into());
        editor.update_model("gateway", "claude-opus-5-6", |m| {
            m.cost = vec![Cost { tier: None, input: 7.0, output: 7.0, cache: Default::default() }];
        });
    });
    let fable = catalog.model("anthropic", "claude-fable-5-2").unwrap();
    assert_eq!((fable.cost[0].input, fable.cost[0].output), (8.0, 40.0));
    assert_eq!(fable.cost[0].cache.read, 0.20);
    assert_eq!(fable.cost[0].cache.write, 2.0, "catalog cache-write pricing is kept");
    assert_eq!(fable.limit.context, 1_000_000);
    assert_eq!(catalog.model("gateway", "claude-opus-5-6").unwrap().cost[0].input, 7.0);
}

#[test]
fn seeds_without_siblings_and_never_invents_the_provider() {
    let catalog = build(|editor| {
        editor.update("anthropic", |p| p.package = "@opencode/ai/providers/anthropic".into());
    });
    let opus = catalog.model("anthropic", "claude-opus-5-6").unwrap();
    assert_eq!(opus.package.as_deref(), Some("@opencode/ai/providers/anthropic"));
    assert_eq!(opus.cost[0].cache.write, -1.0, "no sibling: cache-write price unknown, not $0");
    assert_eq!(opus.limit.context, 1_000_000);
    assert!(opus.variants.iter().any(|v| v.id == "medium"));

    let catalog = build(|_| {});
    assert!(catalog.provider("anthropic").is_none());
}
