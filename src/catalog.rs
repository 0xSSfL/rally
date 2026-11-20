//! Model catalog — ported from PandaCode's `src/model-catalogs.ts` and
//! `src-tauri/src/providers/acp_catalog.rs` (kept in `docs/reference/pandacode/`).
//!
//! Same rules as PandaCode: metadata-only discovery (never a prompt), a
//! cached list with a 5-minute TTL, stale-while-revalidate, and a 30-second
//! retry after a failed refresh. The only difference is the runtime: rally is
//! Rust, so refreshing is synchronous instead of a frontend promise.

use std::collections::HashMap;
use std::process::Command;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const CATALOG_TTL: Duration = Duration::from_secs(5 * 60);
pub const CATALOG_RETRY: Duration = Duration::from_secs(30);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);

/// Mirrors PandaCode's `ProviderModel` / `ModelInfo` picker fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    /// `provider/model`, or `default` to let the CLI use its own config.
    pub id: String,
    pub name: String,
    pub provider: String,
    pub description: String,
}

impl ModelInfo {
    /// Same as PandaCode's `ModelInfo::default_choice()`.
    pub fn default_choice(provider: &str) -> Self {
        Self {
            id: "default".to_string(),
            name: "Default".to_string(),
            provider: provider.to_string(),
            description: "Use the model configured in the CLI".to_string(),
        }
    }
}

#[derive(Clone)]
struct Entry {
    expires: Instant,
    models: Vec<ModelInfo>,
    failed: bool,
}

fn cache() -> &'static Mutex<HashMap<String, Entry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Entry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `opencode models` prints one `provider/model` per line.
pub fn parse_opencode_models(text: &str) -> Vec<ModelInfo> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((provider, model)) = line.split_once('/') else {
            continue;
        };
        if provider.is_empty() || model.is_empty() || model.len() > 200 {
            continue;
        }
        if out.iter().any(|m: &ModelInfo| m.id == line) {
            continue;
        }
        out.push(ModelInfo {
            id: line.to_string(),
            name: model.to_string(),
            provider: provider.to_string(),
            description: String::new(),
        });
    }
    out
}

/// Static fallbacks for CLIs that are not installed (or cannot be queried).
/// PandaCode keeps the same idea in `providers/<id>.rs::models()`.
fn static_models(provider: &str) -> Vec<ModelInfo> {
    let ids: &[&str] = match provider {
        "codex" => &[
            "gpt-5",
            "gpt-5-codex",
            "o3",
            "o4-mini",
        ],
        "claude" => &[
            "claude-sonnet-4-5",
            "claude-opus-4-1",
            "claude-haiku-4-5",
        ],
        _ => &[],
    };
    ids.iter()
        .map(|id| ModelInfo {
            id: (*id).to_string(),
            name: (*id).to_string(),
            provider: provider.to_string(),
            description: String::new(),
        })
        .collect()
}

/// Run `opencode models` with a bounded wait. Metadata only — no inference.
fn discover_opencode() -> Option<Vec<ModelInfo>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = Command::new("opencode").arg("models").output();
        let _ = tx.send(result);
    });
    let output = rx.recv_timeout(DISCOVERY_TIMEOUT).ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let models = parse_opencode_models(&text);
    (!models.is_empty()).then_some(models)
}

/// Refresh one provider's list. Failures keep the previous list for
/// `CATALOG_RETRY` (PandaCode's stale-while-revalidate behavior).
fn refresh(provider: &str, previous: Option<&Entry>) -> Entry {
    let discovered = match provider {
        "opencode" => discover_opencode(),
        _ => {
            let available = Command::new(provider)
                .arg("--version")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if available {
                // A per-CLI discovery command would go here (PandaCode has one
                // adapter file per harness). Until then, use the static list.
                None
            } else {
                None
            }
        }
    };

    match discovered {
        Some(models) => Entry {
            expires: Instant::now() + CATALOG_TTL,
            models,
            failed: false,
        },
        None => {
            let models = static_models(provider);
            let stale = previous.filter(|e| !e.models.is_empty() && !e.failed);
            let (models, failed) = match stale {
                Some(e) => (e.models.clone(), true),
                None => (models, true),
            };
            Entry {
                expires: Instant::now() + if failed { CATALOG_RETRY } else { CATALOG_TTL },
                models,
                failed,
            }
        }
    }
}

/// Cached model list for a provider, including the `Default` choice first
/// (exactly like PandaCode's picker).
pub fn models_for(provider: &str) -> Vec<ModelInfo> {
    let now = Instant::now();
    let mut cache = cache().lock().unwrap();
    let need_refresh = match cache.get(provider) {
        None => true,
        Some(e) => now >= e.expires,
    };
    if need_refresh {
        let previous = cache.get(provider).cloned();
        let entry = refresh(provider, previous.as_ref());
        cache.insert(provider.to_string(), entry);
    }
    let mut out = vec![ModelInfo::default_choice(provider)];
    if let Some(entry) = cache.get(provider) {
        out.extend(entry.models.iter().cloned());
    }
    out
}

/// One flat list for the global picker: all providers, their models, and a
/// `Default` row for each — the "one place for opencode and codex models".
pub fn all_models(providers: &[String]) -> Vec<ModelInfo> {
    let mut out = Vec::new();
    for p in providers {
        out.extend(models_for(p));
    }
    out
}

pub fn clear_cache() {
    cache().lock().unwrap().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_opencode_model_lines() {
        let text = "ollama/gemma4:e2b\nopencode/hy4-flash-free\nbad-line\n\n";
        let models = parse_opencode_models(text);
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "ollama/gemma4:e2b");
        assert_eq!(models[1].provider, "opencode");
        assert_eq!(models[1].name, "hy4-flash-free");
    }

    #[test]
    fn default_choice_matches_pandacode() {
        let d = ModelInfo::default_choice("opencode");
        assert_eq!(d.id, "default");
        assert_eq!(d.description, "Use the model configured in the CLI");
    }
}
