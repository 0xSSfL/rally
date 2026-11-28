//! Service tiers offered as a model's speeds (`packages/app/src/providers/models/speed.ts`).
//!
//! A provider can serve one model at several speeds ("flex", "priority", …). Upstream lists each tier
//! as a model of its own, marked as a speed of a base model, so picking a speed is picking a model and
//! needs no extra wire field. rally does the same: the marker lives in the model's `settings` under
//! [`SPEED_SETTINGS_KEY`] (a free-form object in the API schema), and the tier itself in the existing
//! `serviceTier` setting that every native protocol already knows how to send. The marker is removed
//! before settings reach a provider ([`SETTINGS_KEYS`](super::types::SETTINGS_KEYS)).

use crate::json::Object;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Free-form key in a model's `settings` carrying `{base, id, faster, price}` for a speed entry.
pub const SPEED_SETTINGS_KEY: &str = "rallySpeed";

/// The service tiers models.dev names, slowest first. An unknown tier counts as faster than standard.
pub const TIERS: &[&str] = &["standby", "flex", "priority", "fast", "ultrafast"];
pub const SLOWER: &[&str] = &["standby", "flex"];
/// The value naming the model's standard speed in pickers (no tier selected).
pub const STANDARD: &str = "standard";

/// One speed of a base model, as stored in a speed entry's settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Speed {
    /// Base model id (`Model.Info.id`), the model this is a speed of.
    pub base: String,
    /// Short speed name, e.g. `flex` or `fast`.
    pub id: String,
    /// Whether this tier is faster (rather than slower) than the standard speed.
    pub faster: bool,
    /// Relative price of this tier against the base model (1 = same price).
    pub price: f64,
}

/// `priority` is the tier people know as fast, unless the catalog also lists a `fast` tier.
pub fn speed_id(tier: &str, tiers: &[String]) -> String {
    if tier == "priority" && !tiers.iter().any(|t| t == "fast") {
        "fast".into()
    } else {
        tier.into()
    }
}

pub fn is_faster(tier: &str) -> bool {
    !SLOWER.contains(&tier)
}

pub fn tier_rank(tier: &str) -> usize {
    TIERS.iter().position(|t| *t == tier).unwrap_or(TIERS.len())
}

/// Speeds in display/cycle order: slower ones, the standard speed (no name), then faster ones.
pub fn ordered_ids<'a>(speeds: &'a [Speed]) -> Vec<Option<&'a str>> {
    speeds
        .iter()
        .filter(|s| !s.faster)
        .map(|s| Some(s.id.as_str()))
        .chain([None])
        .chain(speeds.iter().filter(|s| s.faster).map(|s| Some(s.id.as_str())))
        .collect()
}

/// The speed after `current`, wrapping from the fastest back to the slowest. A speed the model no
/// longer has starts over from the slowest, as in upstream `cycleModelSpeed`.
pub fn cycle(current: Option<&str>, speeds: &[Speed]) -> Option<String> {
    let order = ordered_ids(speeds);
    // `None` is the standard speed, which sits in the order between the slower and faster speeds.
    // A speed the model no longer has is `indexOf == -1` upstream, so it starts over at the slowest.
    let index: isize = match current {
        Some(id) => order.iter().position(|s| *s == Some(id)).map(|i| i as isize).unwrap_or(-1),
        None => order.iter().position(Option::is_none).map(|i| i as isize).unwrap_or(-1),
    };
    let next = (index + 1).rem_euclid(order.len() as isize) as usize;
    order[next].map(str::to_string)
}

/// `N× price`, with whole numbers written without decimals as upstream does.
pub fn format_price(price: f64) -> String {
    let rounded = (price * 100.0).round() / 100.0;
    let text = format!("{rounded:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text}× price")
}

pub fn marker(speed: &Speed) -> Value {
    json!({"base": speed.base, "id": speed.id, "faster": speed.faster, "price": speed.price})
}

/// Read the marker from a model's settings.
pub fn read(settings: Option<&Object>) -> Option<Speed> {
    let value = settings?.get(SPEED_SETTINGS_KEY)?.as_object()?;
    Some(Speed {
        base: value.get("base")?.as_str()?.to_string(),
        id: value.get("id")?.as_str()?.to_string(),
        faster: value.get("faster")?.as_bool().unwrap_or(false),
        price: value.get("price").and_then(Value::as_f64).unwrap_or(1.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speed(id: &str, faster: bool, price: f64) -> Speed {
        Speed { base: "base".into(), id: id.into(), faster, price }
    }

    fn speeds() -> Vec<Speed> {
        vec![speed("fast", true, 2.0), speed("flex", false, 0.5), speed("ultrafast", true, 3.0)]
    }

    #[test]
    fn orders_speeds_slowest_first_and_cycles_through_standard() {
        let items = speeds();
        assert_eq!(ordered_ids(&items), [Some("flex"), None, Some("fast"), Some("ultrafast")]);
        assert_eq!(cycle(Some("flex"), &items), None);
        assert_eq!(cycle(None, &items), Some("fast".into()));
        assert_eq!(cycle(Some("fast"), &items), Some("ultrafast".into()));
        assert_eq!(cycle(Some("ultrafast"), &items), Some("flex".into()));
        // A speed the model no longer has starts over from the slowest.
        assert_eq!(cycle(Some("gone"), &items), Some("flex".into()));
    }

    #[test]
    fn a_model_without_speeds_has_only_standard() {
        assert_eq!(ordered_ids(&[]), [None]);
        assert_eq!(cycle(None, &[]), None);
        assert_eq!(cycle(Some("flex"), &[]), None);
    }

    #[test]
    fn priority_is_fast_unless_fast_is_also_listed() {
        assert_eq!(speed_id("priority", &vec!["flex".into(), "priority".into()]), "fast");
        assert_eq!(speed_id("priority", &vec!["fast".into(), "priority".into()]), "priority");
        assert!(is_faster("priority"));
        assert!(!is_faster("flex"));
        assert_eq!(tier_rank("flex"), 1);
        assert_eq!(tier_rank("other"), TIERS.len());
    }

    #[test]
    fn formats_relative_prices_without_trailing_zeroes() {
        assert_eq!(format_price(2.0), "2× price");
        assert_eq!(format_price(0.5), "0.5× price");
        // The upstream rounding is `(price * 100).round() / 100`; 1.255 lands just below 125.5.
        assert_eq!(format_price(1.255), "1.25× price");
        assert_eq!(format_price(1.256), "1.26× price");
    }

    #[test]
    fn marker_round_trips_through_settings() {
        let s = speed("fast", true, 2.0);
        let mut settings = Object::new();
        settings.insert(SPEED_SETTINGS_KEY.into(), marker(&s));
        assert_eq!(read(Some(&settings)), Some(s));
        assert_eq!(read(None), None);
    }
}
