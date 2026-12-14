//! The live-run budget: a live evaluation refuses to start without one, and
//! scheduling stops when the remaining budget cannot cover the next
//! reservation.
//!
//! The cap is conservative, not a guaranteed monetary ceiling: a provider can
//! bill more than the reservation (see [`Reservation`]), and the actual charge
//! is known only after a request completes.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::manifest::{ModelLimit, Pricing};

/// The budget shared by concurrent task workers.
pub type SharedBudget = Arc<Mutex<Option<BudgetTracker>>>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetFile {
    /// Total tokens (all requests, all tasks).
    pub max_tokens: u64,
    /// Total recorded cost in USD.
    pub max_cost_usd: f64,
    /// Upper bound on concurrent tasks.
    pub max_concurrency: u32,
    /// Wall clock for the whole run.
    pub max_wall_clock_s: u64,
}

impl BudgetFile {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let bytes =
            std::fs::read(path).with_context(|| format!("reading budget {}", path.display()))?;
        let budget: BudgetFile = serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing budget {}", path.display()))?;
        budget.validate()?;
        Ok(budget)
    }

    /// Every limit must be a real positive bound: a zero would silently mean
    /// "no work" or "no limit" depending on the reader, so it is refused. The
    /// monetary cap is the exception: an explicitly free campaign sets it to
    /// exactly zero, which is a real bound (nothing may be charged) and is
    /// different from an unknown cost. A negative or non-finite cap is refused.
    pub fn validate(&self) -> anyhow::Result<()> {
        if self.max_tokens == 0 {
            bail!("budget max_tokens must be > 0");
        }
        if !(self.max_cost_usd >= 0.0) || !self.max_cost_usd.is_finite() {
            bail!("budget max_cost_usd must be a non-negative finite number (0 for a free tier)");
        }
        if self.max_concurrency == 0 {
            bail!("budget max_concurrency must be >= 1");
        }
        if self.max_wall_clock_s == 0 {
            bail!("budget max_wall_clock_s must be > 0");
        }
        Ok(())
    }
}

/// Room for auxiliary requests inside an invocation: title generation and a
/// possible compaction, which the runner cannot observe from outside the
/// rally process. It is a named, fixed reserve, not a measurement.
pub const AUXILIARY_REQUEST_RESERVE: u64 = 16_000;

/// A conservative worst-case reservation for one invocation, derived from the
/// model limits pinned in the manifest.
///
/// Formula: `context + 2 × output + AUXILIARY_REQUEST_RESERVE` tokens.
/// The prompt can fill the window; completion is visible output plus hidden
/// reasoning, assumed to be at most as large again; auxiliary requests get the
/// fixed reserve. Cost uses the prompt at the input price and the completion at
/// the output price (cache prices are ignored: the worst case is no cache).
#[derive(Debug, Clone, Serialize)]
pub struct Reservation {
    pub tokens: u64,
    pub cost_usd: Option<f64>,
    pub basis: String,
}

impl Reservation {
    pub fn for_model(limit: &ModelLimit, pricing: Option<&Pricing>) -> Self {
        let prompt = limit.context;
        let completion = limit.output.saturating_mul(2);
        let tokens = prompt
            .saturating_add(completion)
            .saturating_add(AUXILIARY_REQUEST_RESERVE);
        let cost_usd = pricing.map(|p| {
            let input = prompt.saturating_add(AUXILIARY_REQUEST_RESERVE) as f64;
            input * p.input / 1_000_000.0 + completion as f64 * p.output / 1_000_000.0
        });
        Self {
            tokens,
            cost_usd,
            basis: format!(
                "context {prompt} + 2×output {completion} + auxiliary {AUXILIARY_REQUEST_RESERVE}"
            ),
        }
    }
}

/// Spend and in-flight reservations against a [`BudgetFile`].
#[derive(Debug)]
pub struct BudgetTracker {
    file: BudgetFile,
    spent_tokens: u64,
    spent_cost_usd: f64,
    reserved_tokens: u64,
    reserved_cost_usd: f64,
    in_flight: u32,
    started: Instant,
}

impl BudgetTracker {
    pub fn new(file: BudgetFile) -> Self {
        Self {
            file,
            spent_tokens: 0,
            spent_cost_usd: 0.0,
            reserved_tokens: 0,
            reserved_cost_usd: 0.0,
            in_flight: 0,
            started: Instant::now(),
        }
    }

    pub fn concurrency(&self) -> u32 {
        self.file.max_concurrency
    }

    pub fn charge(&mut self, tokens: u64, cost_usd: f64) {
        self.spent_tokens = self.spent_tokens.saturating_add(tokens);
        self.spent_cost_usd += cost_usd;
    }

    /// `Some(reason)` once any limit is reached; the reason names it.
    pub fn exceeded(&self) -> Option<String> {
        if self.spent_tokens >= self.file.max_tokens {
            return Some(format!(
                "token budget reached ({}/{} tokens)",
                self.spent_tokens, self.file.max_tokens
            ));
        }
        if self.spent_cost_usd > self.file.max_cost_usd {
            return Some(format!(
                "cost budget reached (${:.4}/${:.4})",
                self.spent_cost_usd, self.file.max_cost_usd
            ));
        }
        let elapsed = self.started.elapsed().as_secs();
        if elapsed >= self.file.max_wall_clock_s {
            return Some(format!(
                "wall-clock budget reached ({elapsed}/{} s)",
                self.file.max_wall_clock_s
            ));
        }
        None
    }

    /// Whether `reservation` fits in what is left, counting spend **and**
    /// reservations already in flight. An unknown cost never fits: it is not
    /// zero.
    pub fn check(&self, reservation: &Reservation) -> Result<(), String> {
        if let Some(reason) = self.exceeded() {
            return Err(reason);
        }
        let tokens = self
            .spent_tokens
            .saturating_add(self.reserved_tokens)
            .saturating_add(reservation.tokens);
        if tokens > self.file.max_tokens {
            return Err(format!(
                "token budget: {tokens} would exceed {} (spent {}, reserved {}, requested {})",
                self.file.max_tokens, self.spent_tokens, self.reserved_tokens, reservation.tokens
            ));
        }
        let Some(cost) = reservation.cost_usd else {
            return Err(
                "cost reservation unknown: the manifest has no price list, and unknown cost is not zero"
                    .into(),
            );
        };
        let total_cost = self.spent_cost_usd + self.reserved_cost_usd + cost;
        if total_cost > self.file.max_cost_usd {
            return Err(format!(
                "cost budget: ${total_cost:.4} would exceed ${:.4} (spent ${:.4}, reserved ${:.4}, requested ${cost:.4})",
                self.file.max_cost_usd, self.spent_cost_usd, self.reserved_cost_usd
            ));
        }
        Ok(())
    }

    fn hold(&mut self, reservation: &Reservation) {
        self.reserved_tokens = self.reserved_tokens.saturating_add(reservation.tokens);
        self.reserved_cost_usd += reservation.cost_usd.unwrap_or(0.0);
        self.in_flight += 1;
    }

    fn release(&mut self, reservation: &Reservation) {
        self.reserved_tokens = self.reserved_tokens.saturating_sub(reservation.tokens);
        self.reserved_cost_usd =
            (self.reserved_cost_usd - reservation.cost_usd.unwrap_or(0.0)).max(0.0);
        self.in_flight = self.in_flight.saturating_sub(1);
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "limits": self.file,
            "spent_tokens": self.spent_tokens,
            "spent_cost_usd": self.spent_cost_usd,
            "reserved_tokens": self.reserved_tokens,
            "reserved_cost_usd": self.reserved_cost_usd,
            "in_flight": self.in_flight,
            "elapsed_s": self.started.elapsed().as_secs(),
            // A conservative cap, not a guaranteed ceiling: the check happens
            // before an invocation, the charge after it, and a provider can
            // bill more than the reservation.
            "granularity": "checked and reserved per invocation, charged after it; one invocation can overshoot its reservation and a provider can bill more than it"
        })
    }
}

/// Holds one reservation until dropped, on every exit path.
#[derive(Debug)]
pub struct ReservationGuard {
    budget: SharedBudget,
    reservation: Option<Reservation>,
}

impl Drop for ReservationGuard {
    fn drop(&mut self) {
        if let Some(reservation) = self.reservation.take()
            && let Some(tracker) = self.budget.lock().expect("budget").as_mut()
        {
            tracker.release(&reservation);
        }
    }
}

/// Reserve for one invocation, or explain why it does not fit. With no budget
/// configured the guard is inert.
pub fn try_reserve(
    budget: &SharedBudget,
    reservation: &Reservation,
) -> Result<ReservationGuard, String> {
    let mut locked = budget.lock().expect("budget");
    match locked.as_mut() {
        Some(tracker) => {
            tracker.check(reservation)?;
            tracker.hold(reservation);
            drop(locked);
            Ok(ReservationGuard {
                budget: budget.clone(),
                reservation: Some(reservation.clone()),
            })
        }
        None => Ok(ReservationGuard {
            budget: budget.clone(),
            reservation: None,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid() -> BudgetFile {
        BudgetFile {
            max_tokens: 10,
            max_cost_usd: 1.0,
            max_concurrency: 1,
            max_wall_clock_s: 60,
        }
    }

    fn pricing() -> Pricing {
        Pricing {
            input: 1.0,
            output: 2.0,
            cache_read: Some(0.25),
            cache_write: Some(0.5),
            tiers: vec![],
            provenance: crate::pricing::PriceProvenance {
                source_url: "https://example.invalid/test".into(),
                route: "test".into(),
                date: "2026-12-12".into(),
                basis: crate::pricing::PricingBasis::ProviderCharged,
            },
            allow_api_equivalent_estimate: false,
        }
    }

    fn shared(file: BudgetFile) -> SharedBudget {
        Arc::new(Mutex::new(Some(BudgetTracker::new(file))))
    }

    #[test]
    fn refuses_zero_limits() {
        let mut b = valid();
        b.max_tokens = 0;
        assert!(b.validate().is_err());
        let mut b = valid();
        b.max_concurrency = 0;
        assert!(b.validate().is_err());
        let mut b = valid();
        b.max_wall_clock_s = 0;
        assert!(b.validate().is_err());
        assert!(valid().validate().is_ok());
    }

    #[test]
    fn a_free_campaign_accepts_a_zero_cost_cap_and_still_guards_it() {
        // An explicitly free campaign sets the monetary cap to exactly zero. That is a real bound:
        // nothing may be charged. Unknown cost is still refused, and a negative cap is not a budget.
        let mut b = valid();
        b.max_cost_usd = 0.0;
        assert!(b.validate().is_ok());
        let mut b = valid();
        b.max_cost_usd = -1.0;
        assert!(b.validate().is_err());

        let mut tracker = BudgetTracker::new(valid());
        tracker.file.max_cost_usd = 0.0;
        tracker.file.max_tokens = 10_000;
        let free = Reservation { tokens: 1_000, cost_usd: Some(0.0), basis: "test".into() };
        assert!(tracker.check(&free).is_ok(), "a zero-cost reservation fits a zero cap");
        assert_eq!(tracker.exceeded(), None, "spending $0.00 against a $0.00 cap is not exhaustion");
        tracker.charge(1_000, 0.0);
        assert_eq!(tracker.exceeded(), None);
        let charged = Reservation { tokens: 1_000, cost_usd: Some(0.01), basis: "test".into() };
        assert!(tracker.check(&charged).is_err(), "any positive charge exceeds a zero cap");
    }

    #[test]
    fn stops_when_a_limit_is_reached() {
        let mut tracker = BudgetTracker::new(valid());
        assert!(tracker.exceeded().is_none());
        tracker.charge(4, 0.1);
        assert!(tracker.exceeded().is_none());
        tracker.charge(6, 0.1);
        let reason = tracker.exceeded().unwrap();
        assert!(reason.contains("token budget"), "{reason}");
        assert_eq!(tracker.snapshot()["spent_tokens"], json!(10));
    }

    #[test]
    fn a_reservation_covers_prompt_completion_and_auxiliary_requests() {
        let limit = ModelLimit {
            context: 100_000,
            output: 4_096,
        };
        let r = Reservation::for_model(&limit, Some(&pricing()));
        assert_eq!(r.tokens, 100_000 + 8_192 + AUXILIARY_REQUEST_RESERVE);
        // 116k input tokens at $1/M plus 8,192 output tokens at $2/M.
        let expected = 116_000.0 / 1_000_000.0 + 8_192.0 * 2.0 / 1_000_000.0;
        assert!((r.cost_usd.unwrap() - expected).abs() < 1e-12, "{r:?}");
    }

    #[test]
    fn without_a_price_list_cost_is_unknown_not_zero() {
        let r = Reservation::for_model(&ModelLimit::default(), None);
        assert_eq!(r.cost_usd, None);
        let budget = shared(BudgetFile {
            max_tokens: u64::MAX,
            max_cost_usd: 1.0,
            max_concurrency: 1,
            max_wall_clock_s: 60,
        });
        let err = try_reserve(&budget, &r).unwrap_err();
        assert!(err.contains("unknown"), "{err}");
    }

    #[test]
    fn reservations_stack_and_are_released_on_drop() {
        let r = Reservation::for_model(
            &ModelLimit {
                context: 100,
                output: 10,
            },
            Some(&pricing()),
        );
        let budget = shared(BudgetFile {
            max_tokens: r.tokens + 1,
            max_cost_usd: 1_000.0,
            max_concurrency: 1,
            max_wall_clock_s: 60,
        });
        let first = try_reserve(&budget, &r).unwrap();
        let err = try_reserve(&budget, &r).unwrap_err();
        assert!(err.contains("token budget"), "{err}");
        assert_eq!(budget.lock().unwrap().as_ref().unwrap().in_flight, 1);
        drop(first);
        assert!(
            try_reserve(&budget, &r).is_ok(),
            "the dropped reservation must be released"
        );
    }

    #[test]
    fn spend_after_release_still_counts_against_the_next_reservation() {
        let r = Reservation::for_model(
            &ModelLimit {
                context: 100,
                output: 10,
            },
            Some(&pricing()),
        );
        let budget = shared(BudgetFile {
            max_tokens: r.tokens + 10,
            max_cost_usd: 1_000.0,
            max_concurrency: 1,
            max_wall_clock_s: 60,
        });
        drop(try_reserve(&budget, &r).unwrap());
        budget.lock().unwrap().as_mut().unwrap().charge(20, 0.0);
        let err = try_reserve(&budget, &r).unwrap_err();
        assert!(err.contains("token budget"), "{err}");
    }

    #[test]
    fn no_budget_means_an_inert_guard() {
        let budget: SharedBudget = Arc::new(Mutex::new(None));
        let r = Reservation::for_model(&ModelLimit::default(), None);
        assert!(try_reserve(&budget, &r).is_ok());
    }
}
