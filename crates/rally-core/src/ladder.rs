//! Offer a Lead a short, priced list of models it may hand a helper's work to.
//!
//! The `subagent` tool let a Lead pick any model at all, so it either reused
//! itself (paying full price for a grep) or guessed a cheap one that could not
//! call tools. This module answers, deterministically and without a model call:
//! *which cheaper models exist for this parent, what each is good for, and what
//! it costs*. It is a hint, not an override — the Lead still chooses, and an
//! allowlist bounds the choice. Everything here is a pure function of the
//! catalog, so the same inputs produce the same ladder and the transcript can
//! show exactly what was offered.

use rally_ai::catalog::ModelInfo;

/// What a rung is good for, shown to the Lead beside the model id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rung {
    /// Cheap and small-context: lookups, mechanical edits, one-file changes.
    Lookup,
    /// Mid-priced: a bounded implementation in a few files.
    Bounded,
    /// The cheapest still-strong option: focused work that needs tool calling.
    Focused,
}

/// One offered model.
#[derive(Debug, Clone, PartialEq)]
pub struct LadderRung {
    /// `"providerID/modelID"`, plus `#low` for a variant rung.
    pub model: String,
    /// Base-tier input price, USD per million tokens.
    pub input: f64,
    pub output: f64,
    pub rung: Rung,
}

/// One parent model plus the rungs legal for it, cheapest first.
#[derive(Debug, Clone, PartialEq)]
pub struct Ladder {
    pub parent: String,
    pub rungs: Vec<LadderRung>,
    /// Set when the caller supplied an explicit override, so the caller can tell a configured
    /// ladder from a computed one.
    pub explicit: bool,
}

/// Minimum context window a rung must offer. A child still runs the repo's own tools, and a
/// parent with a smaller window must not produce rungs that promise more than the parent has.
pub const MIN_CONTEXT: i64 = 200_000;

/// At most this many rungs, cheapest first.
pub const MAX_RUNGS: usize = 4;

/// A rung cheaper than this fraction of the parent is small enough to be a lookup.
const LOOKUP_SHARE: f64 = 0.25;

/// A rung cheaper than this fraction of the parent is mid-priced.
const BOUNDED_SHARE: f64 = 0.60;

/// The variant id of the parent's lower-effort form.
const LOW: &str = "low";

/// Compute the ladder for `parent` from the catalog.
///
/// `effort` is the parent's reasoning effort (`"low"`, `"medium"`, `"high"`, `"max"`) when the
/// session has one; `None` when it does not. `allowlist` holds glob-less model prefixes
/// (`"providerID/"` or `"providerID/modelID"`); empty means any model is legal.
///
/// `override_rungs` is an explicit `experimental.subagent_ladders` entry for this parent: when it
/// is `Some` and non-empty it wins over the computed list and `explicit` is `true`.
pub fn ladder(
    catalog: &[ModelInfo],
    parent: &str,
    effort: Option<&str>,
    allowlist: &[String],
    override_rungs: Option<&[String]>,
) -> Ladder {
    let parent_model = match catalog.iter().find(|m| m.key() == parent) {
        Some(m) => m,
        // An unknown parent offers nothing: inventing rungs for a model the catalog does not
        // price would be guessing.
        None => return Ladder { parent: parent.to_string(), rungs: vec![], explicit: false },
    };

    let explicit = match override_rungs {
        Some(r) if !r.is_empty() => {
            let rungs = override_order(catalog, r, allowlist);
            return Ladder { parent: parent.to_string(), rungs, explicit: true };
        }
        _ => false,
    };

    let Some(parent_cost) = base_cost(parent_model) else {
        // Without a price for the parent nothing can be ranked against it.
        return Ladder { parent: parent.to_string(), rungs: vec![], explicit };
    };

    let mut rungs = computed_rungs(catalog, parent_model, parent_cost, allowlist);
    rungs.truncate(MAX_RUNGS);

    if let Some(low) = low_variant_rung(parent_model, effort) {
        let low = LadderRung {
            input: parent_cost.input,
            output: parent_cost.output,
            rung: Rung::Focused,
            ..low
        };
        // The parent variant is always allowed: it is the parent itself, already chosen by the
        // Lead, not a new model the allowlist has to vet.
        if rungs.len() < MAX_RUNGS {
            rungs.push(low);
        }
    }

    Ladder { parent: parent.to_string(), rungs, explicit }
}

/// An explicit entry, in the caller's order, capped at [`MAX_RUNGS`].
///
/// A model the catalog does not know is skipped rather than offered unpriced: a ladder may only
/// name models that exist.
fn override_order(catalog: &[ModelInfo], models: &[String], allowlist: &[String]) -> Vec<LadderRung> {
    models
        .iter()
        .take(MAX_RUNGS)
        .filter_map(|model| {
            if !allowed(model, allowlist) {
                return None;
            }
            let cost = base_cost(catalog.iter().find(|m| m.key() == *model)?)?;
            Some(LadderRung { model: model.clone(), input: cost.input, output: cost.output, rung: Rung::Bounded })
        })
        .collect()
}

/// The cheaper same-family models, cheapest first, each labelled against the parent's price.
fn computed_rungs(catalog: &[ModelInfo], parent: &ModelInfo, parent_cost: &Cost0, allowlist: &[String]) -> Vec<LadderRung> {
    // A parent with a smaller window than `MIN_CONTEXT` must not produce children that claim more.
    let min_context = MIN_CONTEXT.min(parent.limit.context);

    let mut candidates: Vec<(Sized, LadderRung)> = Vec::new();
    for model in catalog {
        if model.key() == parent.key() || model.provider_id != parent.provider_id {
            continue;
        }
        if let Some(family) = parent.family.as_deref() {
            if model.family.as_deref() != Some(family) {
                continue;
            }
        }
        if !model.enabled || model.status == rally_ai::catalog::ModelStatus::Deprecated {
            continue;
        }
        if model.kind.as_deref().is_some_and(|k| k != "chat") {
            continue;
        }
        if !model.capabilities.tools || !model.supports_text() {
            continue;
        }
        if model.limit.context < min_context {
            continue;
        }
        let Some(cost) = base_cost(model) else { continue };
        // Strictly cheaper on input and no dearer on output: a rung must never cost more than the
        // parent it replaces.
        if !(cost.input < parent_cost.input) || cost.output > parent_cost.output {
            continue;
        }
        let key = model.key();
        if !allowed(&key, allowlist) {
            continue;
        }
        candidates.push((
            Sized { input: cost.input, output: cost.output, id: model.id.clone() },
            LadderRung { model: key, input: cost.input, output: cost.output, rung: label(cost, parent_cost) },
        ));
    }

    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    candidates.into_iter().map(|(_, rung)| rung).collect()
}

/// Price order: input, then output, then id, so equal-priced rungs come out in a stable order.
#[derive(PartialEq)]
struct Sized {
    input: f64,
    output: f64,
    id: String,
}

impl Eq for Sized {}

impl Ord for Sized {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.input
            .total_cmp(&other.input)
            .then(self.output.total_cmp(&other.output))
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for Sized {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Alias documenting the cost we pass around: the parent's base-tier price.
type Cost0 = rally_ai::catalog::Cost;

/// The base-tier price: the first untiered entry, else the first entry at all.
fn base_cost(model: &ModelInfo) -> Option<&Cost0> {
    model.cost.iter().find(|c| c.tier.is_none()).or_else(|| model.cost.first())
}

/// Where a rung sits relative to its parent. A free parent cannot be ranked by price, so every
/// rung is labelled as the strongest option it could be.
fn label(cost: &Cost0, parent: &Cost0) -> Rung {
    if parent.input <= 0.0 {
        return Rung::Focused;
    }
    let share = cost.input / parent.input;
    if share < LOOKUP_SHARE {
        Rung::Lookup
    } else if share < BOUNDED_SHARE {
        Rung::Bounded
    } else {
        Rung::Focused
    }
}

/// The parent's own `#low` variant, offered only when the parent is running hard enough that
/// lowering its effort is a real saving.
fn low_variant_rung(parent: &ModelInfo, effort: Option<&str>) -> Option<LadderRung> {
    let effort = effort?;
    if effort != "high" && effort != "max" {
        return None;
    }
    parent.variant(LOW)?;
    Some(LadderRung { model: format!("{}#{LOW}", parent.key()), input: 0.0, output: 0.0, rung: Rung::Focused })
}

/// Whether the allowlist admits `model`. An empty list admits everything; a bare `"provider/"`
/// admits that provider's models, anything else must name the model exactly. The `#variant`
/// suffix is ignored, so an entry for the base model also allows its variants.
fn allowed(model: &str, allowlist: &[String]) -> bool {
    if allowlist.is_empty() {
        return true;
    }
    let base = model.split_once('#').map(|(base, _)| base).unwrap_or(model);
    allowlist.iter().any(|entry| {
        if let Some(provider) = entry.strip_suffix('/') {
            base == provider || base.starts_with(&format!("{provider}/"))
        } else {
            entry == base
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_ai::catalog::{Capabilities, Cost, CostCache, CostTier, Limit, ModelStatus, Variant};

    fn priced(provider: &str, id: &str, input: f64, output: f64) -> ModelInfo {
        let mut m = ModelInfo::default_for(provider, id);
        m.cost = vec![Cost { tier: None, input, output, cache: CostCache::default() }];
        m
    }

    fn parent() -> ModelInfo {
        let mut m = priced("p1", "big", 10.0, 30.0);
        m.family = Some("fam".into());
        m
    }

    fn cheap(id: &str, input: f64, output: f64) -> ModelInfo {
        let mut m = priced("p1", id, input, output);
        m.family = Some("fam".into());
        m
    }

    fn ladder_of(catalog: &[ModelInfo]) -> Ladder {
        ladder(catalog, "p1/big", None, &[], None)
    }

    #[test]
    fn cheaper_same_family_is_offered_and_parent_never_is() {
        let catalog = vec![parent(), cheap("small", 1.0, 4.0)];
        let l = ladder_of(&catalog);
        assert_eq!(l.parent, "p1/big");
        assert!(!l.explicit);
        assert_eq!(l.rungs.len(), 1);
        assert_eq!(l.rungs[0].model, "p1/small");
        assert!(!l.rungs.iter().any(|r| r.model == "p1/big"));
    }

    #[test]
    fn another_family_is_excluded() {
        let mut other = priced("p1", "other", 1.0, 2.0);
        other.family = Some("elsewhere".into());
        let catalog = vec![parent(), other, cheap("small", 2.0, 3.0)];
        let models: Vec<String> = ladder_of(&catalog).rungs.into_iter().map(|r| r.model).collect();
        assert_eq!(models, ["p1/small"]);
    }

    #[test]
    fn no_parent_family_means_any_family() {
        let mut p = parent();
        p.family = None;
        let mut other = priced("p1", "other", 1.0, 2.0);
        other.family = Some("elsewhere".into());
        let models: Vec<String> = ladder_of(&[p, other]).rungs.into_iter().map(|r| r.model).collect();
        assert_eq!(models, ["p1/other"]);
    }

    #[test]
    fn model_without_tools_is_excluded() {
        let mut no_tools = cheap("notools", 1.0, 2.0);
        no_tools.capabilities = Capabilities { tools: false, ..Capabilities::default() };
        let models: Vec<String> = ladder_of(&[parent(), no_tools, cheap("tiny", 0.5, 1.0)]).rungs.into_iter().map(|r| r.model).collect();
        assert_eq!(models, ["p1/tiny"]);
    }

    #[test]
    fn small_context_is_excluded_unless_the_parent_is_small_too() {
        let mut narrow = cheap("narrow", 1.0, 1.0);
        narrow.limit = Limit { context: 100_000, ..Limit::default() };
        assert!(ladder_of(&[parent(), narrow.clone()]).rungs.is_empty());

        let mut small_parent = parent();
        small_parent.limit = Limit { context: 100_000, ..Limit::default() };
        let l = ladder(&[small_parent, narrow], "p1/big", None, &[], None);
        assert_eq!(l.rungs.len(), 1, "a 100k parent lowers the bar to 100k");
    }

    #[test]
    fn deprecated_and_disabled_are_excluded() {
        let mut old = cheap("old", 1.0, 1.0);
        old.status = ModelStatus::Deprecated;
        let mut off = cheap("off", 1.0, 1.0);
        off.enabled = false;
        assert!(ladder_of(&[parent(), old, off]).rungs.is_empty());
    }

    #[test]
    fn model_without_cost_is_excluded() {
        let mut free = cheap("free", 0.0, 0.0);
        free.cost.clear();
        assert!(ladder_of(&[parent(), free]).rungs.is_empty());
    }

    #[test]
    fn base_tier_is_the_untiered_entry() {
        let mut m = cheap("tiered", 1.0, 2.0);
        m.cost = vec![
            Cost { tier: Some(CostTier::context(100_000)), input: 9.0, output: 9.0, cache: CostCache::default() },
            Cost { tier: None, input: 1.0, output: 2.0, cache: CostCache::default() },
        ];
        let l = ladder_of(&[parent(), m]);
        assert_eq!(l.rungs[0].input, 1.0);
        assert_eq!(l.rungs[0].output, 2.0);
    }

    #[test]
    fn never_more_expensive_than_the_parent() {
        let dearer = cheap("dearer", 11.0, 12.0);
        let dearer_output = cheap("dearer-output", 1.0, 31.0);
        let equal = cheap("equal", 10.0, 10.0);
        let catalog = vec![parent(), dearer, dearer_output, equal, cheap("small", 2.0, 3.0)];
        let l = ladder_of(&catalog);
        for r in &l.rungs {
            assert!(r.input < 10.0, "rung {} is not cheaper on input", r.model);
            assert!(r.output <= 30.0, "rung {} is dearer on output", r.model);
        }
        assert_eq!(l.rungs.len(), 1);
    }

    #[test]
    fn sorted_cheapest_first_and_capped() {
        let mut catalog = vec![parent()];
        for (id, input) in [("c", 3.0), ("a", 1.0), ("b", 1.0), ("d", 5.0), ("e", 2.0)] {
            catalog.push(cheap(id, input, 1.0));
        }
        let l = ladder_of(&catalog);
        assert_eq!(l.rungs.len(), MAX_RUNGS);
        let models: Vec<&str> = l.rungs.iter().map(|r| r.model.as_str()).collect();
        assert_eq!(models, ["p1/a", "p1/b", "p1/e", "p1/c"], "equal prices break ties by id");
    }

    #[test]
    fn labels_follow_the_share_of_the_parent() {
        let catalog = vec![parent(), cheap("cheap", 1.0, 1.0), cheap("mid", 4.0, 5.0), cheap("near", 9.0, 9.0)];
        let l = ladder_of(&catalog);
        let labels: Vec<Rung> = l.rungs.iter().map(|r| r.rung).collect();
        assert_eq!(labels, [Rung::Lookup, Rung::Bounded, Rung::Focused]);
    }

    #[test]
    fn free_parent_labels_everything_focused() {
        // A free parent can never have cheaper rungs; the label path is still exercised.
        let mut free = parent();
        free.cost = vec![Cost { tier: None, input: 0.0, output: 0.0, cache: CostCache::default() }];
        let l = ladder(&[free], "p1/big", None, &[], None);
        assert!(l.rungs.is_empty());
        assert_eq!(label(&Cost { tier: None, input: 0.0, output: 0.0, cache: CostCache::default() }, &Cost { tier: None, input: 0.0, output: 0.0, cache: CostCache::default() }), Rung::Focused);
    }

    #[test]
    fn low_variant_only_when_running_hard() {
        let mut p = parent();
        p.variants = vec![Variant { id: LOW.into(), ..Variant::default() }];
        let catalog = vec![p.clone(), cheap("small", 1.0, 1.0)];

        for effort in ["high", "max"] {
            let l = ladder(&catalog, "p1/big", Some(effort), &[], None);
            assert_eq!(l.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p1/small", "p1/big#low"], "{effort}");
            let low = l.rungs.last().expect("low rung");
            assert_eq!(low.input, 10.0);
            assert_eq!(low.rung, Rung::Focused);
        }
        for effort in ["low", "medium"] {
            let l = ladder(&catalog, "p1/big", Some(effort), &[], None);
            assert!(!l.rungs.iter().any(|r| r.model == "p1/big#low"), "{effort}");
        }
        assert!(!ladder_of(&catalog).rungs.iter().any(|r| r.model == "p1/big#low"), "no effort");

        let mut no_variant = catalog[1..].to_vec();
        no_variant.insert(0, parent());
        let l = ladder(&no_variant, "p1/big", Some("high"), &[], None);
        assert!(!l.rungs.iter().any(|r| r.model == "p1/big#low"), "parent has no low variant");
    }

    #[test]
    fn override_wins_and_skips_unknown_models() {
        let catalog = vec![parent(), cheap("small", 1.0, 1.0), cheap("mid", 4.0, 4.0)];
        let override_rungs = vec!["p1/mid".to_string(), "p1/ghost".to_string(), "p1/small".to_string()];
        let l = ladder(&catalog, "p1/big", None, &[], Some(&override_rungs));
        assert!(l.explicit);
        let models: Vec<&str> = l.rungs.iter().map(|r| r.model.as_str()).collect();
        assert_eq!(models, ["p1/mid", "p1/small"], "caller order, unknown skipped");
        assert!(l.rungs.iter().all(|r| r.rung == Rung::Bounded));

        let empty: Vec<String> = vec![];
        assert!(!ladder(&catalog, "p1/big", None, &[], Some(&empty)).explicit);
    }

    #[test]
    fn allowlist_filters_rungs() {
        // The computed ladder never crosses providers, so the provider entry only narrows within
        // `p1`; the explicit path is where `p2/*` entries show up.
        let catalog = vec![parent(), cheap("small", 2.0, 3.0), cheap("mid", 4.0, 5.0)];

        let all = ladder(&catalog, "p1/big", None, &[], None);
        assert_eq!(all.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p1/small", "p1/mid"]);

        let provider = ladder(&catalog, "p1/big", None, &["p1/".to_string()], None);
        assert_eq!(provider, all, "a provider entry admits all of its models");

        let exact = ladder(&catalog, "p1/big", None, &["p1/small".to_string()], None);
        assert_eq!(exact.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p1/small"]);

        let mut p2 = priced("p2", "cheap", 1.0, 2.0);
        p2.family = Some("fam".into());
        let mut p2_other = priced("p2", "other", 0.5, 2.0);
        p2_other.family = Some("fam".into());
        let catalog = vec![parent(), cheap("small", 2.0, 3.0), p2, p2_other];
        let override_rungs = vec!["p1/small".to_string(), "p2/cheap".to_string(), "p2/other".to_string()];

        let provider = ladder(&catalog, "p1/big", None, &["p2/".to_string()], Some(&override_rungs));
        assert_eq!(provider.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p2/cheap", "p2/other"]);

        let exact = ladder(&catalog, "p1/big", None, &["p2/cheap".to_string()], Some(&override_rungs));
        assert_eq!(exact.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p2/cheap"]);
    }

    #[test]
    fn allowlist_applies_to_overrides_and_variants() {
        let mut p = parent();
        p.variants = vec![Variant { id: LOW.into(), ..Variant::default() }];
        let catalog = vec![p, cheap("small", 1.0, 1.0), cheap("mid", 4.0, 4.0)];
        let override_rungs = vec!["p1/mid".to_string(), "p1/small".to_string()];
        let l = ladder(&catalog, "p1/big", Some("high"), &["p1/mid".to_string()], Some(&override_rungs));
        assert_eq!(l.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p1/mid"]);

        // `p1/big` allows `p1/big#low` even though the entry has no variant suffix.
        let l = ladder(&catalog, "p1/big", Some("high"), &["p1/big".to_string()], None);
        assert_eq!(l.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p1/big#low"]);
    }

    #[test]
    fn unknown_parent_is_empty() {
        let l = ladder(&[parent()], "p1/absent", None, &[], None);
        assert!(l.rungs.is_empty());
        assert!(!l.explicit);
        assert_eq!(l.parent, "p1/absent");
    }

    #[test]
    fn model_id_may_contain_slashes() {
        let mut nested = priced("p1", "vendor/nested", 1.0, 1.0);
        nested.family = Some("fam".into());
        let l = ladder(&[parent(), nested], "p1/big", None, &[], None);
        assert_eq!(l.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p1/vendor/nested"]);
    }

    #[test]
    fn deterministic() {
        let mut p = parent();
        p.variants = vec![Variant { id: LOW.into(), ..Variant::default() }];
        let catalog = vec![p, cheap("b", 1.0, 1.0), cheap("a", 1.0, 1.0), cheap("c", 5.0, 6.0)];
        let allow = vec!["p1/".to_string()];
        let first = ladder(&catalog, "p1/big", Some("high"), &allow, None);
        let second = ladder(&catalog, "p1/big", Some("high"), &allow, None);
        assert_eq!(first, second);
    }
}
