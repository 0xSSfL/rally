//! Model speeds: a model's service tiers as selectable, remembered speeds.
//!
//! The catalog exposes each tier as a model entry carrying a marker in its `settings`; picking that
//! entry is all it takes to send the tier (the entry's `serviceTier` setting reaches every native
//! protocol). This module reads those entries, orders them around the model's standard speed and
//! remembers the choice in `model.json` — no session-schema migration, no OpenAPI change.

use super::App;
use crate::api::types::{ModelInfo, ModelRef, Speed};
use crate::util::locale::titlecase;

/// Service tiers in slow-to-fast order; an unknown tier sorts after the known ones.
const TIERS: &[&str] = &["standby", "flex", "priority", "fast", "ultrafast"];
pub(super) const STANDARD: &str = "standard";

fn rank(id: &str) -> usize {
    TIERS.iter().position(|t| *t == id).unwrap_or(TIERS.len())
}

/// Speeds in display/cycle order: slower ones, standard, then faster ones.
pub(super) fn ordered(speeds: &[Speed]) -> Vec<Option<String>> {
    let mut items = speeds.to_vec();
    items.sort_by_key(|s| (s.faster, rank(&s.id), s.id.clone()));
    items
        .iter()
        .filter(|s| !s.faster)
        .map(|s| Some(s.id.clone()))
        .chain([None])
        .chain(items.iter().filter(|s| s.faster).map(|s| Some(s.id.clone())))
        .collect()
}

/// The speed after `current`, wrapping from the fastest back to the slowest. A speed the model no
/// longer has starts over from the slowest, matching upstream `cycleModelSpeed`.
pub(super) fn cycle(current: Option<&str>, speeds: &[Speed]) -> Option<String> {
    let order = ordered(speeds);
    let index: isize = match current {
        Some(id) => order.iter().position(|s| s.as_deref() == Some(id)).map(|i| i as isize).unwrap_or(-1),
        None => order.iter().position(Option::is_none).map(|i| i as isize).unwrap_or(-1),
    };
    let next = (index + 1).rem_euclid(order.len() as isize) as usize;
    order[next].clone()
}

/// `N× price` with whole numbers written without decimals (as upstream does).
pub(super) fn format_price(price: f64) -> String {
    let rounded = (price * 100.0).round() / 100.0;
    let text = format!("{rounded:.2}");
    format!("{}× price", text.trim_end_matches('0').trim_end_matches('.'))
}

impl App {
    /// The model whose speeds are shown: a speed entry points back at its base model.
    pub fn speed_base_info(&self) -> Option<ModelInfo> {
        let current = self.current_model()?;
        let info = self.model_info(&current.provider_id, &current.id)?;
        match info.speed() {
            Some(speed) => self.model_info(&current.provider_id, &speed.base),
            None => Some(info),
        }
    }

    /// All other speeds of the current model, slowest first. Empty for a model without tiers.
    pub fn speeds(&self) -> Vec<Speed> {
        let Some(base) = self.speed_base_info() else { return vec![] };
        let mut out: Vec<Speed> = self
            .picker_models()
            .into_iter()
            .filter(|m| m.provider_id == base.provider_id)
            .filter_map(|m| m.speed())
            .filter(|s| s.base == base.id)
            .collect();
        out.sort_by_key(|s| (s.faster, rank(&s.id), s.id.clone()));
        out
    }

    /// The speed the current model is running at; `None` means its standard speed.
    pub fn current_speed(&self) -> Option<String> {
        let m = self.current_model()?;
        self.model_info(&m.provider_id, &m.id)?.speed().map(|s| s.id)
    }

    /// Model entry for a speed of the current model; `None` selects the standard speed.
    pub fn speed_target(&self, id: Option<&str>) -> Option<ModelRef> {
        let base = self.speed_base_info()?;
        let variant = self.current_model()?.variant;
        let model = match id {
            None => base,
            Some(id) => self
                .picker_models()
                .into_iter()
                .find(|m| {
                    m.provider_id == base.provider_id
                        && m.speed().is_some_and(|s| s.base == base.id && s.id == id)
                })?,
        };
        Some(ModelRef { provider_id: model.provider_id, id: model.id, variant })
    }

    /// Switch to a speed (or back to standard) and remember it for this model.
    pub fn set_speed(&mut self, id: Option<&str>) -> bool {
        let Some(target) = self.speed_target(id) else { return false };
        let key = format!("{}/{}", target.provider_id, self.speed_base_info().map(|m| m.id).unwrap_or_default());
        self.models.set_speed(&key, id);
        // `set_model` would re-apply the remembered speed; a user picking a speed is already there.
        self.set_model_inner(target, false);
        true
    }

    /// Apply the remembered speed when a model is picked, unless the pick is itself a speed entry.
    pub(super) fn apply_remembered_speed(&self, mut m: ModelRef) -> ModelRef {
        let Some(info) = self.model_info(&m.provider_id, &m.id) else { return m };
        if info.speed().is_some() {
            return m;
        }
        let key = format!("{}/{}", m.provider_id, m.id);
        let Some(id) = self.models.speed(&key) else { return m };
        let Some(base) = self.model_info(&m.provider_id, &m.id) else { return m };
        let target = self.picker_models().into_iter().find(|x| {
            x.provider_id == m.provider_id && x.speed().is_some_and(|s| s.base == base.id && s.id == id)
        });
        if let Some(target) = target {
            m.id = target.id;
        }
        m
    }
}

/// The picker rows: slower speeds, standard, faster speeds. `Standard` is the sentinel value.
pub(super) fn options(speeds: &[Speed], current: Option<&str>) -> Vec<(String, String, Option<String>)> {
    let row = |s: &Speed| (titlecase(&s.id), s.id.clone(), Some(format_price(s.price)));
    let mut out: Vec<(String, String, Option<String>)> = speeds.iter().filter(|s| !s.faster).map(row).collect();
    out.push(("Standard".into(), STANDARD.into(), None));
    out.extend(speeds.iter().filter(|s| s.faster).map(row));
    if let Some(id) = current
        && id != STANDARD
        && !out.iter().any(|(_, value, _)| value == id)
    {
        // A stale remembered speed still gets a row so the user can see what is selected.
        out.push((titlecase(id), id.into(), None));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::types::{ModelInfo, ModelVariant};
    use serde_json::{Value, json};

    fn model(id: &str, speed: Option<Value>) -> ModelInfo {
        let mut extra = std::collections::HashMap::new();
        if let Some(speed) = speed {
            extra.insert("settings".to_string(), json!({"rallySpeed": speed}));
        }
        ModelInfo {
            id: id.into(),
            provider_id: "openai".into(),
            name: id.into(),
            variants: vec![ModelVariant { id: "high".into() }],
            extra,
            ..Default::default()
        }
    }

    fn speed(id: &str, faster: bool, price: f64) -> Speed {
        Speed { base: "gpt".into(), id: id.into(), faster, price }
    }

    #[test]
    fn orders_speeds_around_standard_and_cycles() {
        let items = vec![speed("fast", true, 2.0), speed("flex", false, 0.5), speed("ultrafast", true, 3.0)];
        assert_eq!(ordered(&items), [Some("flex".into()), None, Some("fast".into()), Some("ultrafast".into())]);
        assert_eq!(cycle(None, &items), Some("fast".into()));
        assert_eq!(cycle(Some("flex"), &items), None);
        assert_eq!(cycle(Some("ultrafast"), &items), Some("flex".into()));
        assert_eq!(cycle(Some("gone"), &items), Some("flex".into()));
        assert_eq!(cycle(None, &[]), None);
    }

    #[test]
    fn dialog_rows_have_relative_prices_and_a_standard_row() {
        let rows = options(&[speed("fast", true, 2.0), speed("flex", false, 0.5)], None);
        assert_eq!(rows[0], ("Flex".into(), "flex".into(), Some("0.5× price".into())));
        assert_eq!(rows[1], ("Standard".into(), "standard".into(), None));
        assert_eq!(rows[2], ("Fast".into(), "fast".into(), Some("2× price".into())));
    }

    #[test]
    fn app_derives_speeds_remembers_a_choice_and_reapplies_it() {
        let mut a = super::super::tests::app();
        let base = model("gpt", None);
        let flex = model("gpt-flex", Some(json!({"base": "gpt", "id": "flex", "faster": false, "price": 0.5})));
        let fast = model("gpt-fast", Some(json!({"base": "gpt", "id": "fast", "faster": true, "price": 2.0})));
        a.store.location_mut("/work/proj").models = Some(vec![base, flex, fast]);
        a.default_model = Some(ModelRef { provider_id: "openai".into(), id: "gpt".into(), variant: None });
        a.model_selection.clear();

        assert_eq!(a.speeds().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["flex", "fast"]);
        assert_eq!(a.current_speed(), None);
        assert!(a.set_speed(Some("flex")));
        assert_eq!(a.current_model().map(|m| m.id), Some("gpt-flex".into()));
        assert_eq!(a.current_speed(), Some("flex".into()));
        assert_eq!(a.models.speed("openai/gpt"), Some("flex".into()));
        assert_eq!(a.speed_base_info().map(|m| m.id), Some("gpt".into()));

        // Picking the base model again restores the remembered speed.
        a.set_model(ModelRef { provider_id: "openai".into(), id: "gpt".into(), variant: None }, false);
        assert_eq!(a.current_model().map(|m| m.id), Some("gpt-flex".into()));

        // Cycling from standard goes to the first faster speed; standard clears the preference.
        assert!(a.set_speed(None));
        assert_eq!(a.current_model().map(|m| m.id), Some("gpt".into()));
        assert_eq!(a.models.speed("openai/gpt"), None);
    }

    #[test]
    fn a_model_without_tiers_has_no_speeds() {
        let mut a = super::super::tests::app();
        a.store.location_mut("/work/proj").models = Some(vec![model("gpt", None)]);
        a.default_model = Some(ModelRef { provider_id: "openai".into(), id: "gpt".into(), variant: None });
        a.model_selection.clear();
        assert!(a.speeds().is_empty());
        assert!(!a.set_speed(Some("fast")));
    }

    fn app_with_speeds() -> App {
        let mut a = super::super::tests::app();
        a.store.location_mut("/work/proj").models = Some(vec![
            model("gpt", None),
            model("gpt-flex", Some(json!({"base": "gpt", "id": "flex", "faster": false, "price": 0.5}))),
            model("gpt-fast", Some(json!({"base": "gpt", "id": "fast", "faster": true, "price": 2.0}))),
        ]);
        a.default_model = Some(ModelRef { provider_id: "openai".into(), id: "gpt".into(), variant: None });
        a.model_selection.clear();
        a
    }

    #[test]
    fn speed_list_command_opens_a_dialog_with_prices_and_fast_alias() {
        let mut a = app_with_speeds();
        let list = a.commands().into_iter().find(|c| c.id == "speed.list").expect("speed.list command");
        assert_eq!(list.slash, Some("speed"));
        assert!(list.aliases.contains(&"fast"));
        assert!(a.commands().iter().any(|c| c.id == "speed.cycle"));
        a.run_command("speed.list", None);
        let d = a.dialogs.last_mut().expect("dialog");
        assert_eq!(d.purpose, "speed");
        let s = d.sel().expect("select");
        let rows: Vec<_> = s.options.iter().map(|o| (o.title.as_str(), o.footer.as_deref())).collect();
        assert_eq!(
            rows,
            [
                ("Flex", Some("0.5× price")),
                ("Standard", None),
                ("Fast", Some("2× price")),
            ]
        );
        assert_eq!(s.current.as_deref(), Some("standard"));
    }

    #[test]
    fn speed_cycle_moves_to_the_first_faster_speed() {
        let mut a = app_with_speeds();
        a.run_command("speed.cycle", None);
        assert_eq!(a.current_model().map(|m| m.id), Some("gpt-fast".into()));
        a.run_command("speed.cycle", None);
        assert_eq!(a.current_model().map(|m| m.id), Some("gpt-flex".into()));
    }

    #[test]
    fn speed_commands_are_quiet_for_a_model_without_tiers() {
        let mut a = super::super::tests::app();
        a.store.location_mut("/work/proj").models = Some(vec![model("gpt", None)]);
        a.default_model = Some(ModelRef { provider_id: "openai".into(), id: "gpt".into(), variant: None });
        a.model_selection.clear();
        a.run_command("speed.list", None);
        assert!(a.dialogs.is_empty());
        assert_eq!(a.toast.as_ref().map(|t| t.title.as_deref()), Some(Some("No speeds available")));
        a.toast = None;
        a.run_command("speed.cycle", None);
        assert_eq!(a.current_model().map(|m| m.id), Some("gpt".into()));
        assert_eq!(a.toast.as_ref().map(|t| t.message.as_str()), Some("The current model does not support any speeds."));
        assert!(!a.commands().iter().any(|c| c.id == "speed.list" && c.palette));
    }
}
