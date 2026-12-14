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

/// A model's base-tier price `(input, output)` per million tokens, when the catalog prices it:
/// what [`decide`] bounds a rung against its parent with.
pub fn model_price(catalog: &[ModelInfo], model: &str) -> Option<(f64, f64)> {
    let entry = catalog.iter().find(|m| m.key() == model)?;
    let cost = base_cost(entry)?;
    Some((cost.input, cost.output))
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

/// The cheapest rung that can still do a helper's share of a task with this profile (HO-31): a
/// clear, small ask is a lookup; a risky or ambiguous one needs the strongest option. Pure and
/// catalog-independent: it labels the staffing plan's budget, not an actual model.
pub fn suggested_rung(risk: u32, length: u32, ambiguity: u32) -> Rung {
    if risk >= 70 || ambiguity >= 60 {
        Rung::Focused
    } else if risk >= 35 || length >= 50 {
        Rung::Bounded
    } else {
        Rung::Lookup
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

/// What measured outcomes say about one model, as the ladder reads them (H-AO4). Built from the
/// outcome ledger ([`crate::provider_usage::ModelOutcome`]) by the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct OutcomeScore {
    pub model: String,
    pub requests: u64,
    /// Successful requests over all requests.
    pub success_rate: f64,
    /// Processed tokens per success, when anything succeeded.
    pub tokens_per_success: Option<f64>,
    pub reviewer_defects: u64,
}

/// How a rung may be chosen. The default changes nothing: every switch is off, so a caller that
/// has not been wired for measured selection keeps the parent exactly as today.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SelectionPolicy {
    /// Order rungs by measured outcomes. Phase one is logging only, so the default is off.
    pub measured: bool,
    /// Without measured data, choose the cheapest rung instead of the parent. Maps to
    /// `experimental.subagent_default_rung` (the plan's rollback key).
    pub default_rung: bool,
    /// Prefer rungs of one class (e.g. from [`suggested_rung`]), falling back to any eligible rung.
    pub preferred: Option<Rung>,
    /// Allow a rung dearer than the parent. The plan's default is no.
    pub permit_above_parent: bool,
    /// Allow a paid rung. The default is no: only a free rung is auto-selected.
    pub allow_paid: bool,
}

/// The rung a child should get, or `None` to keep the parent, with the recorded reason.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub chosen: Option<LadderRung>,
    pub reason: String,
}

impl Selection {
    fn keep(parent: &str, reason: impl Into<String>) -> Self {
        Selection { chosen: None, reason: format!("keep {parent}: {}", reason.into()) }
    }
}

/// Choose a child's model from `ladder`, under hard bounds that cannot be configured away: the
/// model must be allowlisted for this parent, must be on the parent's provider, and must not cost
/// more than the parent (input or output) unless `permit_above_parent`.
///
/// Within those bounds a paid rung needs `allow_paid`, and then:
/// - `measured` with outcome data picks the highest success rate (ties: fewer tokens per success,
///   then lower price);
/// - otherwise `default_rung` picks the cheapest eligible rung;
/// - otherwise the parent is kept and the reason says the ladder was advisory.
pub fn decide(
    ladder: &Ladder,
    parent: (f64, f64),
    allowlist: &[String],
    scores: &[OutcomeScore],
    policy: SelectionPolicy,
) -> Selection {
    let (parent_input, parent_output) = parent;
    let provider = ladder.parent.split('/').next().unwrap_or_default();
    let mut eligible: Vec<&LadderRung> = ladder
        .rungs
        .iter()
        .filter(|rung| allowed(&rung.model, allowlist))
        .filter(|rung| rung.model.split('/').next() == Some(provider))
        .filter(|rung| policy.permit_above_parent || (rung.input <= parent_input && rung.output <= parent_output))
        .filter(|rung| policy.allow_paid || (rung.input == 0.0 && rung.output == 0.0))
        .collect();
    if let Some(preferred) = policy.preferred {
        let matching: Vec<&LadderRung> = eligible.iter().copied().filter(|rung| rung.rung == preferred).collect();
        if !matching.is_empty() {
            eligible = matching;
        }
    }
    eligible.sort_by(|a, b| a.input.total_cmp(&b.input).then(a.output.total_cmp(&b.output)).then_with(|| a.model.cmp(&b.model)));
    if eligible.is_empty() {
        return Selection::keep(&ladder.parent, "no rung within the allowlist, provider and price bounds");
    }
    if policy.measured {
        let scored: Vec<(&LadderRung, &OutcomeScore)> = eligible
            .iter()
            .filter_map(|rung| scores.iter().find(|score| score.model == rung.model).map(|score| (*rung, score)))
            .collect();
        if let Some((rung, score)) = scored.into_iter().min_by(|a, b| {
            b.1.success_rate
                .total_cmp(&a.1.success_rate)
                .then(a.1.tokens_per_success.unwrap_or(f64::MAX).total_cmp(&b.1.tokens_per_success.unwrap_or(f64::MAX)))
                .then(a.0.input.total_cmp(&b.0.input))
        }) {
            return Selection {
                chosen: Some(rung.clone()),
                reason: format!("measured: {:.0}% success over {} requests", score.success_rate * 100.0, score.requests),
            };
        }
        return Selection::keep(&ladder.parent, "measured selection is on but no eligible rung has an outcome");
    }
    if policy.default_rung {
        let rung = eligible[0].clone();
        return Selection { chosen: Some(rung.clone()), reason: format!("cheapest eligible rung ({})", rung.model) };
    }
    Selection::keep(&ladder.parent, "advisory only: measured selection and default rung are off")
}

// ---------------------------------------------------------------------------------------------
// HO-34: utility-model profiles and resolution precedence
// ---------------------------------------------------------------------------------------------

/// The auxiliary request a model is resolved for. These are the five roles HO-34 names; only
/// `Vision` needs image input, and only `Compaction` must fit the main model's context window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UtilityRole {
    Compaction,
    Title,
    Warming,
    Vision,
    Summary,
}

impl UtilityRole {
    pub const ALL: [UtilityRole; 5] =
        [UtilityRole::Compaction, UtilityRole::Title, UtilityRole::Warming, UtilityRole::Vision, UtilityRole::Summary];

    pub fn as_str(self) -> &'static str {
        match self {
            UtilityRole::Compaction => "compaction",
            UtilityRole::Title => "title",
            UtilityRole::Warming => "warming",
            UtilityRole::Vision => "vision",
            UtilityRole::Summary => "summary",
        }
    }

    /// `vision` is the one role whose model must accept images.
    pub fn needs_image(self) -> bool {
        matches!(self, UtilityRole::Vision)
    }

    /// A compaction summary replaces the main history, so its model must hold at least as much.
    pub fn needs_main_context(self) -> bool {
        matches!(self, UtilityRole::Compaction)
    }
}

/// `models.utility`: the per-role model pins. Empty is today's behaviour (the session model,
/// then the catalog default), so an absent block changes nothing.
///
/// Integration (not wired in this round, the call sites are `title.rs`, `compaction.rs` and
/// `warming.rs`): `models.utility.{compaction,title,warming,vision,summary}` in `rally.json` maps
/// to these fields; each call site passes its explicit request model and the session model to
/// [`resolve_utility`] and records [`UtilityResolution::telemetry`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UtilityProfile {
    pub compaction: Option<String>,
    pub title: Option<String>,
    pub warming: Option<String>,
    pub vision: Option<String>,
    pub summary: Option<String>,
}

impl UtilityProfile {
    pub fn get(&self, role: UtilityRole) -> Option<&str> {
        match role {
            UtilityRole::Compaction => self.compaction.as_deref(),
            UtilityRole::Title => self.title.as_deref(),
            UtilityRole::Warming => self.warming.as_deref(),
            UtilityRole::Vision => self.vision.as_deref(),
            UtilityRole::Summary => self.summary.as_deref(),
        }
    }

    pub fn set(&mut self, role: UtilityRole, model: impl Into<String>) {
        let model = Some(model.into());
        match role {
            UtilityRole::Compaction => self.compaction = model,
            UtilityRole::Title => self.title = model,
            UtilityRole::Warming => self.warming = model,
            UtilityRole::Vision => self.vision = model,
            UtilityRole::Summary => self.summary = model,
        }
    }

    pub fn is_empty(&self) -> bool {
        UtilityRole::ALL.iter().all(|role| self.get(*role).is_none())
    }
}

/// Where the resolved utility model came from, in precedence order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtilitySource {
    /// The request itself named a model.
    Explicit,
    /// `models.utility.<role>`.
    Profile,
    /// The session's own model.
    Session,
    /// The catalog's default model.
    CatalogDefault,
}

impl UtilitySource {
    pub fn as_str(self) -> &'static str {
        match self {
            UtilitySource::Explicit => "explicit",
            UtilitySource::Profile => "profile",
            UtilitySource::Session => "session",
            UtilitySource::CatalogDefault => "catalog_default",
        }
    }
}

/// The chosen model and why. `telemetry` is the record HO-37 would persist; the resolver never
/// runs a request, so this is the only thing it can report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UtilityResolution {
    pub role: UtilityRole,
    /// `provider/model`, with `#variant` when one was named.
    pub model: String,
    pub source: UtilitySource,
    pub reason: String,
}

impl UtilityResolution {
    pub fn telemetry(&self) -> serde_json::Value {
        serde_json::json!({
            "role": self.role.as_str(),
            "model": self.model,
            "source": self.source.as_str(),
            "reason": self.reason,
        })
    }
}

/// `models.utility` from the location's config documents, or the empty profile when none is
/// declared (which resolves exactly as today: the call site's choice, then the session model).
pub fn utility_profile(entries: &[rally_config::schema::Entry]) -> UtilityProfile {
    let utility = rally_config::fold::utility_models(entries);
    UtilityProfile {
        compaction: utility.compaction,
        title: utility.title,
        warming: utility.warming,
        vision: utility.vision,
        summary: utility.summary,
    }
}

/// `provider/model[#variant]`, the catalog key form the ladder and the utility resolver use.
pub fn model_key(model: &rally_schema::types::ModelRef) -> String {
    match &model.variant {
        Some(variant) => format!("{}/{}#{variant}", model.provider_id, model.id),
        None => format!("{}/{}", model.provider_id, model.id),
    }
}

/// The inverse of [`model_key`]: the provider is the first segment, while the model id may
/// itself contain slashes.
pub fn model_ref(key: &str) -> Option<rally_schema::types::ModelRef> {
    let (base, variant) = match key.split_once('#') {
        Some((base, variant)) => (base, Some(variant.to_string())),
        None => (key, None),
    };
    let (provider_id, id) = base.split_once('/')?;
    (!provider_id.is_empty() && !id.is_empty()).then(|| rally_schema::types::ModelRef {
        provider_id: provider_id.to_string(),
        id: id.to_string(),
        variant,
    })
}

/// Record a utility resolution: the tuple HO-37 would persist (`role`, `model`, `source`,
/// `reason`), logged until a request-accounting field exists for it.
pub fn log_utility(resolution: &UtilityResolution) {
    tracing::debug!(
        role = resolution.role.as_str(),
        model = %resolution.model,
        source = resolution.source.as_str(),
        reason = %resolution.reason,
        "utility model resolved"
    );
}

/// A named utility model that cannot serve its role. The source is kept so the message can say
/// which precedence level was unfit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UtilityError {
    pub role: UtilityRole,
    pub model: String,
    pub source: UtilitySource,
    pub reason: String,
}

impl std::fmt::Display for UtilityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "UTILITY_MODEL_UNFIT: {} model {:?} ({}) cannot serve {}: {}",
            self.source.as_str(),
            self.model,
            self.role.as_str(),
            self.role.as_str(),
            self.reason
        )
    }
}

impl std::error::Error for UtilityError {}

/// Resolve the model for `role` with HO-34's documented precedence:
///
/// 1. the explicit request model,
/// 2. the `models.utility.<role>` profile,
/// 3. the session model,
/// 4. the catalog default.
///
/// The first level that names a non-empty model wins, and it is then validated: it must be in
/// `catalog`, enabled, not deprecated, text-capable, image-capable for [`UtilityRole::Vision`]
/// and large enough for [`UtilityRole::Compaction`] when `main_context` is known. A named but
/// unfit model is **refused**; it never silently falls through to a lower level. With an empty
/// profile and no explicit model this is exactly today's choice (session, then default).
pub fn resolve_utility(
    role: UtilityRole,
    explicit: Option<&str>,
    profile: &UtilityProfile,
    session_model: Option<&str>,
    catalog_default: Option<&str>,
    catalog: &[ModelInfo],
    main_context: Option<i64>,
) -> Result<UtilityResolution, UtilityError> {
    let levels = [
        (UtilitySource::Explicit, explicit),
        (UtilitySource::Profile, profile.get(role)),
        (UtilitySource::Session, session_model),
        (UtilitySource::CatalogDefault, catalog_default),
    ];
    let refuse = |source: UtilitySource, model: &str, reason: String| UtilityError {
        role,
        model: model.to_string(),
        source,
        reason,
    };
    let Some((source, model)) = levels
        .into_iter()
        .find_map(|(source, model)| model.filter(|m| !m.trim().is_empty()).map(|m| (source, m.trim())))
    else {
        return Err(refuse(
            UtilitySource::CatalogDefault,
            "",
            "no model was named at any precedence level".into(),
        ));
    };
    let (base, variant) = model.split_once('#').map(|(base, variant)| (base, Some(variant))).unwrap_or((model, None));
    let Some(entry) = catalog.iter().find(|entry| entry.key() == base) else {
        return Err(refuse(source, model, "the model is not in the live catalog".into()));
    };
    if !entry.enabled {
        return Err(refuse(source, model, "the model is disabled".into()));
    }
    if entry.status == rally_ai::catalog::ModelStatus::Deprecated {
        return Err(refuse(source, model, "the model is deprecated".into()));
    }
    if let Some(variant) = variant {
        if !entry.variants.iter().any(|v| v.id == variant) {
            return Err(refuse(source, model, format!("the model has no variant {variant:?}")));
        }
    }
    if !entry.supports_text() {
        return Err(refuse(source, model, "the model does not produce text".into()));
    }
    if role.needs_image() && !entry.capabilities.input.iter().any(|input| input.as_str() == "image") {
        return Err(refuse(source, model, "the model does not accept image input".into()));
    }
    if role.needs_main_context() {
        if let Some(main) = main_context.filter(|context| *context > 0) {
            if entry.limit.context < main {
                return Err(refuse(
                    source,
                    model,
                    format!(
                        "its context window {} is smaller than the main model's {main}",
                        entry.limit.context
                    ),
                ));
            }
        }
    }
    let reason = match source {
        UtilitySource::Explicit => "named by the request".to_string(),
        UtilitySource::Profile => format!("models.utility.{}", role.as_str()),
        UtilitySource::Session => "the session model".to_string(),
        UtilitySource::CatalogDefault => "the catalog default".to_string(),
    };
    Ok(UtilityResolution { role, model: model.to_string(), source, reason })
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

    #[test]
    fn the_suggested_rung_follows_risk_and_ambiguity() {
        assert_eq!(suggested_rung(0, 0, 0), Rung::Lookup);
        assert_eq!(suggested_rung(20, 10, 10), Rung::Lookup);
        assert_eq!(suggested_rung(40, 10, 10), Rung::Bounded);
        assert_eq!(suggested_rung(10, 60, 10), Rung::Bounded);
        assert_eq!(suggested_rung(70, 0, 0), Rung::Focused);
        assert_eq!(suggested_rung(0, 0, 60), Rung::Focused, "ambiguity needs the strongest option");
    }

    #[test]
    fn model_keys_round_trip_and_the_utility_profile_is_empty_by_default() {
        let model = rally_schema::types::ModelRef {
            provider_id: "openai".into(),
            id: "vendor/gpt".into(),
            variant: Some("high".into()),
        };
        assert_eq!(model_key(&model), "openai/vendor/gpt#high");
        assert_eq!(model_ref(&model_key(&model)), Some(model));
        assert_eq!(model_ref("no-slash"), None);
        assert_eq!(model_ref("p/"), None);
        // `models.utility` is not in rally-config yet: the code default is an empty profile,
        // which resolves exactly as today.
        assert!(utility_profile(&[]).is_empty());
        let catalog = vec![priced("p1", "big", 10.0, 30.0)];
        assert_eq!(model_price(&catalog, "p1/big"), Some((10.0, 30.0)));
        assert_eq!(model_price(&catalog, "p1/missing"), None);
    }

    #[test]
    fn the_utility_profile_reads_models_utility_per_role() {
        use rally_config::decode::Decode;
        let entry = |value: serde_json::Value| {
            let info = rally_config::schema::Info::decode(&value).expect("config");
            rally_config::schema::Entry::document(None, info)
        };
        let global =
            entry(serde_json::json!({"models": {"utility": {"title": "p/tiny", "compaction": "p/mid#low"}}}));
        let profile = utility_profile(&[global.clone()]);
        assert_eq!(profile.title.as_deref(), Some("p/tiny"));
        assert_eq!(profile.compaction.as_deref(), Some("p/mid#low"));
        assert_eq!(profile.vision, None);
        // Folded per role: a project override of one role keeps the others.
        let project = entry(serde_json::json!({"models": {"utility": {"title": "p/small"}}}));
        let profile = utility_profile(&[global, project]);
        assert_eq!(profile.title.as_deref(), Some("p/small"));
        assert_eq!(profile.compaction.as_deref(), Some("p/mid#low"), "the global pin survives");
    }

    fn score(model: &str, requests: u64, success_rate: f64, tokens_per_success: Option<f64>) -> OutcomeScore {
        OutcomeScore { model: model.into(), requests, success_rate, tokens_per_success, reviewer_defects: 0 }
    }

    /// HO-33: with every switch off the ladder stays advisory and the parent is kept.
    #[test]
    fn no_policy_keeps_the_parent() {
        let l = ladder_of(&[parent(), cheap("small", 1.0, 4.0)]);
        let d = decide(&l, (10.0, 30.0), &[], &[], SelectionPolicy::default());
        assert_eq!(d.chosen, None);
        assert!(d.reason.starts_with("keep p1/big"), "{}", d.reason);
    }

    /// HO-33: the default rung is the cheapest eligible one, and a paid rung needs an opt-in.
    #[test]
    fn default_rung_picks_the_cheapest_free_rung() {
        let catalog = vec![parent(), cheap("paid", 1.0, 1.0), cheap("free-b", 0.0, 0.0), cheap("free-a", 0.0, 0.0)];
        let l = ladder_of(&catalog);
        let policy = SelectionPolicy { default_rung: true, ..Default::default() };
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[], policy).chosen.unwrap().model, "p1/free-a");
        let paid_only = ladder_of(&[parent(), cheap("paid", 1.0, 1.0)]);
        assert_eq!(decide(&paid_only, (10.0, 30.0), &[], &[], policy).chosen, None, "a paid rung is not auto-selected");
        let allow = SelectionPolicy { allow_paid: true, ..policy };
        assert_eq!(decide(&paid_only, (10.0, 30.0), &[], &[], allow).chosen.unwrap().model, "p1/paid");
    }

    /// HO-33/H-AO4: measured data orders rungs by success, then efficiency; absent data never
    /// silently falls back to the cheapest rung.
    #[test]
    fn measured_selection_prefers_success_then_efficiency() {
        let l = ladder_of(&[parent(), cheap("a", 0.0, 0.0), cheap("b", 0.0, 0.0)]);
        let policy = SelectionPolicy { measured: true, default_rung: true, ..Default::default() };
        let a = score("p1/a", 10, 0.9, Some(200.0));
        let b = score("p1/b", 10, 0.5, Some(100.0));
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[a.clone(), b.clone()], policy).chosen.unwrap().model, "p1/a");
        // Equal success: fewer tokens per success wins.
        let b = OutcomeScore { success_rate: 0.9, ..b };
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[a, b], policy).chosen.unwrap().model, "p1/b");
        let d = decide(&l, (10.0, 30.0), &[], &[], policy);
        assert_eq!(d.chosen, None);
        assert!(d.reason.contains("no eligible rung has an outcome"), "{}", d.reason);
    }

    /// The allowlist is a hard bound even for a model with perfect measured outcomes.
    #[test]
    fn the_allowlist_is_a_hard_bound() {
        let catalog = vec![parent(), cheap("allowed", 0.0, 0.0), cheap("secret", 0.0, 0.0)];
        let allowlist = vec!["p1/allowed".to_string()];
        let l = ladder(&catalog, "p1/big", None, &allowlist, None);
        assert_eq!(l.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p1/allowed"]);
        let scores = vec![score("p1/secret", 100, 1.0, Some(1.0))];
        let policy = SelectionPolicy { default_rung: true, allow_paid: true, ..Default::default() };
        assert_eq!(decide(&l, (10.0, 30.0), &allowlist, &scores, policy).chosen.unwrap().model, "p1/allowed");
        // Even a ladder that somehow carries an unlisted model is never chosen.
        let mut tampered = l.clone();
        tampered.rungs.push(LadderRung { model: "p1/secret".into(), input: 0.0, output: 0.0, rung: Rung::Lookup });
        assert_eq!(decide(&tampered, (10.0, 30.0), &allowlist, &scores, policy).chosen.unwrap().model, "p1/allowed");
    }

    /// HO-33: no automatic pick may leave the parent's provider, whatever the ladder carries.
    #[test]
    fn another_provider_is_never_auto_selected() {
        let catalog = vec![parent(), priced("p2", "other", 0.0, 0.0)];
        let l = ladder(&catalog, "p1/big", None, &[], Some(&["p2/other".to_string()]));
        assert_eq!(l.rungs.iter().map(|r| r.model.as_str()).collect::<Vec<_>>(), ["p2/other"]);
        let policy = SelectionPolicy { default_rung: true, allow_paid: true, ..Default::default() };
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[], policy).chosen, None);
    }

    /// HO-33: a pick above the parent's price needs the explicit permit, on either price field.
    #[test]
    fn an_above_parent_pick_needs_the_explicit_permit() {
        let l = ladder(&[parent(), priced("p1", "expensive", 20.0, 40.0)], "p1/big", None, &[], Some(&["p1/expensive".to_string()]));
        let policy = SelectionPolicy { default_rung: true, allow_paid: true, ..Default::default() };
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[], policy).chosen, None);
        let permit = SelectionPolicy { permit_above_parent: true, ..policy };
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[], permit).chosen.unwrap().model, "p1/expensive");
        // The output price alone also bounds it.
        let l = ladder(&[parent(), priced("p1", "pricey-output", 1.0, 31.0)], "p1/big", None, &[], Some(&["p1/pricey-output".to_string()]));
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[], policy).chosen, None);
    }

    /// A preferred class narrows the choice when it can, never to nothing.
    #[test]
    fn a_preferred_class_narrows_but_never_empties() {
        let catalog = vec![parent(), cheap("look", 0.5, 1.0), cheap("focus", 9.0, 29.0)];
        let l = ladder_of(&catalog);
        let policy = SelectionPolicy { default_rung: true, allow_paid: true, preferred: Some(Rung::Focused), ..Default::default() };
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[], policy).chosen.unwrap().model, "p1/focus");
        // No rung of the preferred class: the eligible set is not emptied.
        let l = ladder_of(&[parent(), cheap("look", 0.0, 0.0)]);
        let policy = SelectionPolicy { default_rung: true, preferred: Some(Rung::Focused), ..Default::default() };
        assert_eq!(decide(&l, (10.0, 30.0), &[], &[], policy).chosen.unwrap().model, "p1/look");
    }

    // ---- HO-34: utility-model precedence ------------------------------------------------------

    fn utility_model(id: &str, context: i64, image: bool) -> ModelInfo {
        let mut model = ModelInfo::default_for("p1", id);
        model.limit = Limit { context, ..Limit::default() };
        model.capabilities.input = if image {
            vec!["text".into(), "image".into()]
        } else {
            vec!["text".into()]
        };
        model
    }

    /// HO-34: explicit request model → utility profile → session model → catalog default.
    #[test]
    fn utility_precedence_is_explicit_then_profile_then_session_then_default() {
        let catalog = vec![
            utility_model("explicit", 100_000, false),
            utility_model("profile", 100_000, false),
            utility_model("session", 100_000, false),
            utility_model("default", 100_000, false),
        ];
        let mut profile = UtilityProfile::default();
        profile.set(UtilityRole::Title, "p1/profile");
        let resolve = |explicit: Option<&str>, session: Option<&str>, default: Option<&str>| {
            resolve_utility(UtilityRole::Title, explicit, &profile, session, default, &catalog, None).unwrap()
        };
        let r = resolve(Some("p1/explicit"), Some("p1/session"), Some("p1/default"));
        assert_eq!((r.model.as_str(), r.source), ("p1/explicit", UtilitySource::Explicit));
        let r = resolve(None, Some("p1/session"), Some("p1/default"));
        assert_eq!((r.model.as_str(), r.source), ("p1/profile", UtilitySource::Profile));
        let empty = UtilityProfile::default();
        assert!(empty.is_empty());
        let r = resolve_utility(UtilityRole::Title, None, &empty, Some("p1/session"), Some("p1/default"), &catalog, None).unwrap();
        assert_eq!((r.model.as_str(), r.source), ("p1/session", UtilitySource::Session));
        let r = resolve_utility(UtilityRole::Title, None, &empty, None, Some("p1/default"), &catalog, None).unwrap();
        assert_eq!((r.model.as_str(), r.source), ("p1/default", UtilitySource::CatalogDefault));
        let err = resolve_utility(UtilityRole::Title, None, &empty, None, None, &catalog, None).unwrap_err();
        assert!(err.to_string().contains("no model was named"), "{err}");
    }

    /// HO-34: an unfit model is refused with a reason, and a named level never falls back.
    #[test]
    fn an_unfit_utility_model_is_refused_with_its_reason() {
        let catalog = vec![utility_model("small", 8_000, false), utility_model("text-only", 100_000, false)];
        let profile = UtilityProfile::default();
        let err = resolve_utility(UtilityRole::Compaction, Some("p1/small"), &profile, None, None, &catalog, Some(100_000)).unwrap_err();
        assert!(err.to_string().contains("smaller than the main model"), "{err}");
        let err = resolve_utility(UtilityRole::Vision, Some("p1/text-only"), &profile, None, None, &catalog, None).unwrap_err();
        assert!(err.to_string().contains("image"), "{err}");
        let err = resolve_utility(UtilityRole::Title, Some("p1/ghost"), &profile, None, None, &catalog, None).unwrap_err();
        assert!(err.to_string().contains("not in the live catalog"), "{err}");
        // The explicit level is unfit, but the session model would fit: still refused, never silent.
        let err = resolve_utility(UtilityRole::Compaction, Some("p1/small"), &profile, Some("p1/text-only"), None, &catalog, Some(100_000)).unwrap_err();
        assert_eq!(err.source, UtilitySource::Explicit);
        // A variant must exist.
        let err = resolve_utility(UtilityRole::Title, Some("p1/text-only#high"), &profile, None, None, &catalog, None).unwrap_err();
        assert!(err.to_string().contains("variant"), "{err}");
    }

    /// HO-34: the telemetry record names the actual model and its source.
    #[test]
    fn utility_telemetry_names_the_model_and_source() {
        let catalog = vec![utility_model("m", 100_000, false)];
        let r = resolve_utility(UtilityRole::Summary, None, &UtilityProfile::default(), Some("p1/m"), None, &catalog, None).unwrap();
        let telemetry = r.telemetry();
        assert_eq!(telemetry["role"], "summary");
        assert_eq!(telemetry["model"], "p1/m");
        assert_eq!(telemetry["source"], "session");
        assert!(telemetry["reason"].as_str().unwrap().contains("session"), "{telemetry}");
    }

    /// HO-34: with no profile and no explicit model every role keeps today's choice.
    #[test]
    fn utility_defaults_change_nothing_when_the_profile_is_absent() {
        let catalog = vec![utility_model("m", 100_000, true)];
        let profile = UtilityProfile::default();
        for role in UtilityRole::ALL {
            let r = resolve_utility(role, None, &profile, Some("p1/m"), Some("p1/m"), &catalog, Some(50_000)).unwrap();
            assert_eq!(r.source, UtilitySource::Session, "{}", role.as_str());
            assert_eq!(r.model, "p1/m");
        }
    }
}
