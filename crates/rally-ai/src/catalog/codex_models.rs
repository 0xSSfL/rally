//! Codex's model allow-list (`codex-rs/model-provider/src/models_endpoint.rs`): the models OpenAI
//! serves to a ChatGPT account at `GET /backend-api/codex/models`, which the Codex client treats as
//! the whole truth instead of guessing from model ids.
//!
//! The response is ~850 KB, mostly `model_messages` and `base_instructions` prose; [`CodexModel`]
//! keeps the fields the catalog needs. [`CodexCatalog::bundled`] is that list as captured at build
//! time, used until the runtime fetch (in `rally-core`) returns a fresh one.

use once_cell::sync::Lazy;
use serde_json::Value;

/// The mode suffixes models.dev expands from `experimental.modes`, longest first: a slug that merely
/// contains a dash (`gpt-5.6-sol`, `codex-auto-review`) is never split on it.
const MODES: &[&str] = &["ultrafast", "fast", "flex", "pro"];

/// Codex's default usable fraction of the context window for input
/// (`default_effective_context_window_percent`).
pub const DEFAULT_EFFECTIVE_CONTEXT_WINDOW_PERCENT: i64 = 95;

/// Codex's own catalog request version (`GET /models?client_version=`), sent as rally's version.
///
/// Codex sends its `CARGO_PKG_VERSION`, and rally sends `rally_util::version::VERSION` the same way.
/// The server gates each model on its `minimal_client_version`, so a model added above rally's
/// version is not offered until rally's version passes it — exactly as it is for an older Codex.
/// The query parameter is mandatory: without it (or with an unparseable value) the endpoint answers
/// `400 missing query.client_version` or an empty list.
pub fn client_version() -> &'static str {
    rally_util::version::VERSION
}

/// `Visibility`: `"list"` models are offered in the picker, `"hide"` ones are internal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    List,
    Hide,
}

impl Visibility {
    fn parse(value: &str) -> Option<Visibility> {
        match value {
            "list" => Some(Visibility::List),
            "hide" => Some(Visibility::Hide),
            _ => None,
        }
    }
}

/// One model from the Codex `/models` response, trimmed to what the catalog needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexModel {
    /// The API model id.
    pub slug: String,
    /// The picker label.
    pub display_name: String,
    pub visibility: Visibility,
    /// Whether API-key mode may use it (ChatGPT mode shows every visible model).
    pub supported_in_api: bool,
    /// Picker order, ascending.
    pub priority: i32,
    pub context_window: Option<i64>,
    /// Usable fraction of `context_window` for input (`usable_context_window`).
    pub effective_context_window_percent: i64,
    /// The efforts that exist (`low` … `ultra`).
    pub supported_reasoning_levels: Vec<String>,
    /// The extra speed tiers (`fast`).
    pub additional_speed_tiers: Vec<String>,
    /// The service tiers (`priority`).
    pub service_tiers: Vec<String>,
}

impl CodexModel {
    /// `ModelInfo::usable_context_window`: `context * percent / 100`.
    pub fn usable_context_window(&self) -> Option<i64> {
        self.context_window.map(|window| window * self.effective_context_window_percent / 100)
    }

    /// Whether `mode` (the suffix of `<slug>-<mode>`) is a speed tier this model advertises.
    pub fn supports_mode(&self, mode: &str) -> bool {
        self.additional_speed_tiers.iter().any(|tier| tier == mode)
    }
}

/// A whole `/models` answer, sorted by `priority` ascending.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CodexCatalog {
    models: Vec<CodexModel>,
}

/// A non-empty string field.
fn text<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> Result<&'a str, String> {
    match object.get(key).and_then(Value::as_str) {
        Some(value) => Ok(value),
        None => Err(format!("a model has no `{key}`")),
    }
}

/// The strings of an array field (`None`/`null` when absent); any other shape is rejected.
fn strings(object: &serde_json::Map<String, Value>, key: &str, of: impl Fn(&Value) -> Option<Vec<String>>) -> Result<Vec<String>, String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(vec![]),
        Some(value) => of(value).ok_or_else(|| format!("a model's `{key}` is malformed")),
    }
}

fn plain_strings(value: &Value) -> Option<Vec<String>> {
    value.as_array()?.iter().map(|v| v.as_str().map(String::from)).collect()
}

/// Reasoning efforts: the live endpoint sends `{"effort": "low"}` objects, the bundled asset the bare
/// names; both shapes decode.
fn efforts(value: &Value) -> Option<Vec<String>> {
    value.as_array()?.iter().map(|level| match level {
        Value::String(effort) => Some(effort.clone()),
        other => other.get("effort")?.as_str().map(String::from),
    }).collect()
}

/// Service tiers: the live endpoint sends `{"id": "priority"}` objects, the bundled asset the bare
/// names; both shapes decode.
fn tier_ids(value: &Value) -> Option<Vec<String>> {
    value.as_array()?.iter().map(|tier| match tier {
        Value::String(id) => Some(id.clone()),
        other => other.get("id")?.as_str().map(String::from),
    }).collect()
}

fn integer(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
}

impl CodexCatalog {
    /// Decode `{"models": [...]}`, sorted by `priority` (stable) and with duplicate slugs rejected —
    /// the contract Codex enforces: "model catalog must contain unique, non-empty model slugs".
    pub fn decode(body: &Value) -> Result<CodexCatalog, String> {
        let list = body.get("models").and_then(Value::as_array).ok_or("the catalog has no `models` array")?;
        let mut models = Vec::with_capacity(list.len());
        for value in list {
            let object = value.as_object().ok_or("a model is not an object")?;
            let slug = text(object, "slug")?;
            if slug.is_empty() {
                return Err("the catalog has an empty model slug".into());
            }
            let visibility = Visibility::parse(text(object, "visibility")?).ok_or_else(|| format!("`{slug}` has an unknown visibility"))?;
            let priority = object.get("priority").and_then(integer).ok_or_else(|| format!("`{slug}` has no `priority`"))?;
            models.push(CodexModel {
                slug: slug.to_string(),
                display_name: text(object, "display_name")?.to_string(),
                visibility,
                supported_in_api: object.get("supported_in_api").and_then(Value::as_bool).unwrap_or(true),
                priority: i32::try_from(priority).map_err(|_| format!("`{slug}` has an out-of-range `priority`"))?,
                context_window: object.get("context_window").and_then(integer),
                effective_context_window_percent: object
                    .get("effective_context_window_percent")
                    .and_then(integer)
                    .unwrap_or(DEFAULT_EFFECTIVE_CONTEXT_WINDOW_PERCENT),
                supported_reasoning_levels: strings(object, "supported_reasoning_levels", efforts)?,
                additional_speed_tiers: strings(object, "additional_speed_tiers", plain_strings)?,
                service_tiers: strings(object, "service_tiers", tier_ids)?,
            });
        }
        models.sort_by_key(|m| m.priority);
        for pair in models.windows(2) {
            if pair[0].slug == pair[1].slug {
                return Err(format!("the catalog has a duplicate model slug `{}`", pair[0].slug));
            }
        }
        Ok(CodexCatalog { models })
    }

    /// The catalog bundled with this build (`assets/codex/models.json`): the capture of a real
    /// account's answer, used until the runtime fetch has returned one, or when it fails.
    pub fn bundled() -> &'static CodexCatalog {
        static BUNDLED: Lazy<CodexCatalog> = Lazy::new(|| {
            let body: Value = serde_json::from_str(include_str!("../../../../assets/codex/models.json"))
                .expect("assets/codex/models.json is valid JSON");
            CodexCatalog::decode(&body).expect("assets/codex/models.json is a valid Codex catalog")
        });
        &BUNDLED
    }

    /// Models in `priority` order.
    pub fn models(&self) -> &[CodexModel] {
        &self.models
    }

    /// Models in `priority` order that the picker offers (`visibility == "list"`).
    pub fn visible(&self) -> impl Iterator<Item = &CodexModel> {
        self.models.iter().filter(|m| m.visibility == Visibility::List)
    }

    pub fn get(&self, slug: &str) -> Option<&CodexModel> {
        self.models.iter().find(|m| m.slug == slug)
    }

    /// The first visible model: Codex's default pick (`mark_default_by_picker_visibility`).
    pub fn default_model(&self) -> Option<&CodexModel> {
        self.visible().next()
    }
}

/// The models.dev mode suffix of an id (`gpt-6.2-sol-fast` -> `Some(("gpt-6.2-sol", "fast"))`), for
/// the ids models.dev expands from `experimental.modes`.
pub fn split_mode(id: &str) -> Option<(&str, &str)> {
    MODES.iter().find_map(|mode| {
        let base = id.strip_suffix(mode)?.strip_suffix('-')?;
        (!base.is_empty()).then_some((base, *mode))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_catalog_is_ordered_and_has_ten_visible_models() {
        let bundled = CodexCatalog::bundled();
        assert_eq!(bundled.models().len(), 12);
        let visible: Vec<&str> = bundled.visible().map(|m| m.slug.as_str()).collect();
        assert_eq!(
            visible,
            [
                "gpt-6.2-sol",
                "gpt-6.2-astra",
                "gpt-6.1-sol",
                "gpt-6.1-terra",
                "gpt-6-astra",
                "gpt-6-sol",
                "gpt-6-luna",
                "gpt-5.6-sol",
                "gpt-5.6-terra",
                "gpt-5.6-luna",
            ]
        );
        assert_eq!(bundled.default_model().map(|m| m.slug.as_str()), Some("gpt-6.2-sol"));
        assert_eq!(bundled.get("gpt-reserve").map(|m| m.visibility), Some(Visibility::Hide));
        assert_eq!(bundled.get("codex-auto-review").map(|m| m.visibility), Some(Visibility::Hide));
        let sol = bundled.get("gpt-6.2-sol").unwrap();
        assert_eq!(sol.context_window, Some(500_000));
        assert_eq!(sol.usable_context_window(), Some(475_000));
        assert!(sol.supports_mode("fast"));
        assert!(!sol.supports_mode("flex"));
        assert_eq!(sol.display_name, "GPT-6.2-Sol");
    }

    #[test]
    fn decode_sorts_by_priority_and_rejects_bad_catalogs() {
        let body = serde_json::json!({"models": [
            {"slug": "b", "display_name": "B", "visibility": "list", "priority": 2, "context_window": 1000},
            {"slug": "a", "display_name": "A", "visibility": "hide", "priority": 1,
             "supported_reasoning_levels": [{"effort": "low"}],
             "additional_speed_tiers": ["fast"], "service_tiers": [{"id": "priority"}]},
        ]});
        let catalog = CodexCatalog::decode(&body).unwrap();
        assert_eq!(catalog.models().iter().map(|m| m.slug.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(catalog.models()[0].effective_context_window_percent, DEFAULT_EFFECTIVE_CONTEXT_WINDOW_PERCENT);
        assert_eq!(catalog.models()[0].supported_reasoning_levels, ["low"]);
        assert_eq!(catalog.models()[0].service_tiers, ["priority"]);
        assert_eq!(catalog.models()[1].additional_speed_tiers, Vec::<String>::new());
        assert!(catalog.visible().count() == 1);

        for bad in [
            serde_json::json!([]),
            serde_json::json!({"models": {}}),
            serde_json::json!({"models": [{"slug": "", "display_name": "A", "visibility": "list", "priority": 1}]}),
            serde_json::json!({"models": [{"slug": "a", "display_name": "A", "visibility": "shown", "priority": 1}]}),
            serde_json::json!({"models": [{"slug": "a", "display_name": "A", "visibility": "list"}]}),
            serde_json::json!({"models": [
                {"slug": "a", "display_name": "A", "visibility": "list", "priority": 1},
                {"slug": "a", "display_name": "A", "visibility": "list", "priority": 2},
            ]}),
        ] {
            assert!(CodexCatalog::decode(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn splits_only_the_modes_models_dev_emits() {
        assert_eq!(split_mode("gpt-6.2-sol-fast"), Some(("gpt-6.2-sol", "fast")));
        assert_eq!(split_mode("gpt-6.1-sol-ultrafast"), Some(("gpt-6.1-sol", "ultrafast")));
        assert_eq!(split_mode("gpt-6-astra-healthcare-fast"), Some(("gpt-6-astra-healthcare", "fast")));
        assert_eq!(split_mode("gpt-6.2-sol-flex"), Some(("gpt-6.2-sol", "flex")));
        assert_eq!(split_mode("gpt-6.2-sol-pro"), Some(("gpt-6.2-sol", "pro")));
        for id in ["gpt-5.6-sol", "gpt-daybreak-blue-latest", "codex-auto-review", "fast", "-fast", ""] {
            assert_eq!(split_mode(id), None, "{id}");
        }
    }

    #[test]
    fn the_client_version_is_a_dotted_version() {
        let version = client_version();
        assert_eq!(version.split('.').count(), 3, "{version}");
        assert!(version.split('.').all(|part| part.parse::<u32>().is_ok()), "{version}");
    }
}
