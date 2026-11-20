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
