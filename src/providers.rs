//! Built-in providers and user-defined provider loading.

use anyhow::{Context, Result};
use std::path::Path;

use crate::models::*;

fn cli(id: &str, name: &str, cmd: &[&str]) -> Provider {
    Provider {
        id: id.to_string(),
        name: name.to_string(),
        kind: ProviderKind::Cli,
        command: Some(cmd.iter().map(|c| c.to_string()).collect()),
        env: Vec::new(),
        api: None,
    }
}

/// Providers that ship with rally: the coding CLIs already on this machine.
pub fn built_in_providers() -> Vec<Provider> {
    vec![
        cli("opencode", "OpenCode", &["opencode"]),
        cli("codex", "Codex", &["codex"]),
        cli("claude", "Claude Code", &["claude"]),
    ]
}

#[derive(serde::Deserialize)]
struct ProvidersFile {
    providers: Vec<Provider>,
}

/// Load user-defined providers from `~/.config/rally/providers.json`.
/// The file mirrors opencode.json: providers have `id`, `name`, `env` and
/// either `type: "cli"` with a `command`, or `type: "api"` with an
/// `api: { base_url, api_key_env, model }` block.
pub fn load_user_providers(path: &Path) -> Vec<Provider> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<ProvidersFile>(&text)
        .map(|f| f.providers)
        .unwrap_or_default()
}

/// Merge user providers into the built-ins: same id replaces the built-in.
pub fn merge_providers(mut builtins: Vec<Provider>, user: Vec<Provider>) -> Vec<Provider> {
    for p in user {
        match builtins.iter_mut().find(|b| b.id == p.id) {
            Some(existing) => *existing = p,
            None => builtins.push(p),
        }
    }
    builtins
}

// ---------- opencode.json import ----------

/// Parse the provider map of an opencode config (`~/.config/opencode/opencode.json`).
///
/// Entries that expose a `settings.baseURL` and an env var (`env[0]`) become
/// rally API providers. Providers without an env var or model are skipped:
/// we can't attach a rally API key without an env var (opencode itself can
/// use stored auth, which rally doesn't read).
pub fn import_opencode_providers_from_text(text: &str) -> Vec<Provider> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let Some(providers) = v.get("providers").and_then(|p| p.as_object()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (id, obj) in providers {
        let Some(settings) = obj.get("settings").and_then(|s| s.as_object()) else {
            continue;
        };
        let Some(base_url) = settings
            .get("baseURL")
            .and_then(|u| u.as_str())
            .map(str::trim)
            .filter(|u| !u.is_empty())
        else {
            continue;
        };
        let Some(api_key_env) = obj
            .get("env")
            .and_then(|e| e.as_array())
            .and_then(|arr| arr.first())
            .and_then(|e| e.as_str())
            .map(str::to_string)
        else {
            continue;
        };
        let model = settings
            .get("model")
            .and_then(|m| m.as_str())
            .map(str::to_string)
            .or_else(|| {
                obj.get("models")
                    .and_then(|m| m.as_object())
                    .and_then(|mo| mo.keys().next().cloned())
            });
        let Some(model) = model else {
            continue;
        };
        let name = obj
            .get("name")
            .or_else(|| settings.get("name"))
            .and_then(|n| n.as_str())
            .unwrap_or(id)
            .to_string();
        out.push(Provider {
            id: id.clone(),
            name,
            kind: ProviderKind::Api,
            command: None,
            env: vec![],
            api: Some(ApiConfig {
                base_url: base_url.to_string(),
                api_key_env,
                model,
                extra_headers: vec![],
            }),
        });
    }
    out
}

/// Read `~/.config/opencode/opencode.json` and import its API providers.
pub fn import_opencode_providers() -> Vec<Provider> {
    let path = dirs::home_dir()
        .map(|h| h.join(".config").join("opencode").join("opencode.json"))
        .unwrap_or_default();
    import_opencode_providers_from_text(&std::fs::read_to_string(&path).unwrap_or_default())
}

/// Write a providers.json example (used when rally creates a fresh config).
pub fn write_example_providers(path: &Path) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let example = r#"{
  "providers": [
    {
      "id": "gpt",
      "name": "GPT-5",
      "type": "api",
      "api": {
        "base_url": "https://api.openai.com/v1",
        "api_key_env": "OPENAI_API_KEY",
        "model": "gpt-5"
      }
    },
    {
      "id": "my-editor",
      "name": "My Editor CLI",
      "type": "cli",
      "command": ["my-agent", "--port", "8080"],
      "env": ["MY_AGENT_TOKEN"]
    }
  ]
}
"#;
    std::fs::write(path, example).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_opencode_providers() {
        let text = r#"{
            "providers": {
                "prov-a": {
                    "name": "Provider A",
                    "env": ["PROV_A_KEY"],
                    "settings": { "baseURL": "https://api.example.com/v1" },
                    "models": { "model-x": { "name": "Model X" } }
                },
                "prov-b": {
                    "name": "Provider B",
                    "env": ["PROV_B_KEY"],
                    "settings": { "baseURL": "https://api2.example.com/v1", "model": "model-y" },
                    "models": { "model-y": {} }
                }
            }
        }"#;
        let out = import_opencode_providers_from_text(text);
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|p| p.id == "prov-a").unwrap();
        assert_eq!(a.name, "Provider A");
        let api = a.api.as_ref().unwrap();
        assert_eq!(api.base_url, "https://api.example.com/v1");
        assert_eq!(api.api_key_env, "PROV_A_KEY");
        assert_eq!(api.model, "model-x");
        assert_eq!(a.kind, ProviderKind::Api);
        let b = out.iter().find(|p| p.id == "prov-b").unwrap();
        assert_eq!(b.api.as_ref().unwrap().model, "model-y");
    }

    #[test]
    fn skips_providers_without_env_baseurl_or_model() {
        let text = r#"{
            "providers": {
                "noenv": {
                    "name": "No Env",
                    "settings": { "baseURL": "https://x.example/v1" },
                    "models": { "m": {} }
                },
                "nobase": {
                    "name": "No Base",
                    "env": ["KEY"],
                    "models": { "m": {} }
                },
                "nomodel": {
                    "name": "No Model",
                    "env": ["KEY"],
                    "settings": { "baseURL": "https://x.example/v1" }
                }
            }
        }"#;
        assert!(import_opencode_providers_from_text(text).is_empty());
        assert!(import_opencode_providers_from_text("{}").is_empty());
        assert!(import_opencode_providers_from_text("not json").is_empty());
        assert!(import_opencode_providers_from_text(r#"{"providers": {"p": {}}}"#).is_empty());
    }
}

