//! Adding a custom OpenAI-compatible provider from the TUI (`/connect` → "Add a custom provider…").
//!
//! The provider lands in rally's own `rally.json` (`<config>/rally.json`, i.e.
//! `~/.config/rally/rally.json`), the same file the catalog already reads configured providers
//! from (`rally_core::models::Models::build_catalog_at`). rally never writes into opencode's config
//! directory or to an `opencode.json[c]` fallback (see `AGENTS.md`, "rally owns its data"); the
//! format is shared, the file name and directory are not.
//!
//! The hint in [`foreign_provider_hint`] is the only thing that ever looks at opencode's directory,
//! and only to read: a user who declared a provider there needs to be told where rally looks instead
//! of seeing an empty list and guessing.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::util::jsonc_edit::{ModifyOptions, Segment, apply_modify};

/// The package every custom OpenAI-compatible endpoint uses (`Config.Provider.package`).
pub const OPENAI_COMPATIBLE: &str = "@opencode/ai/providers/openai-compatible";

/// rally's provider config file: `<config>/rally.json`.
pub fn provider_config_path() -> PathBuf {
    crate::util::paths::config_dir().join("rally.json")
}

/// opencode's own global config directory. Only [`foreign_provider_hint`] reads it, and never writes.
fn foreign_config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| rally_util::Global::resolve().home.join(".config"));
    base.join("opencode")
}

/// A provider as the form collected it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomProvider {
    /// Provider id (`provider/model` references use it).
    pub id: String,
    pub name: String,
    pub base_url: String,
    /// Environment variable the API key is read from (`Config.Provider.env`).
    pub env: String,
    pub model: String,
}

impl CustomProvider {
    /// `providers.<id>` as the config schema spells it.
    pub fn to_value(&self) -> Value {
        let mut models = Map::new();
        models.insert(self.model.clone(), json!({ "name": self.model }));
        json!({
            "name": self.name,
            "env": [self.env],
            "package": OPENAI_COMPATIBLE,
            "settings": { "baseURL": self.base_url },
            "models": Value::Object(models),
        })
    }

    /// The provider id as it can appear in `provider/model`: no whitespace, `/` or `.` (a `/` would
    /// make the id unaddressable and a `.` collides with the dotted paths the TUI edits).
    pub fn valid_id(id: &str) -> bool {
        !id.is_empty()
            && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && !id.starts_with('-')
    }

    /// An environment variable name the shell can export (`[A-Za-z_][A-Za-z0-9_]*`).
    pub fn valid_env(name: &str) -> bool {
        let mut chars = name.chars();
        match chars.next() {
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
            _ => return false,
        }
        chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// An http(s) base URL without a trailing slash (the client appends `/chat/completions`).
    pub fn valid_base_url(url: &str) -> bool {
        url.starts_with("http://") || url.starts_with("https://")
    }

    /// The first field that cannot be written, as the message the form shows under it.
    pub fn validate(&self) -> Result<(), (&'static str, String)> {
        if !Self::valid_id(&self.id) {
            return Err(("id", "Use letters, digits, - and _ only".into()));
        }
        if self.name.trim().is_empty() {
            return Err(("name", "Answer required".into()));
        }
        if !Self::valid_base_url(&self.base_url) {
            return Err(("baseURL", "Must start with http:// or https://".into()));
        }
        if !Self::valid_env(&self.env) {
            return Err(("env", "Must be a variable name such as MY_API_KEY".into()));
        }
        if self.model.trim().is_empty() {
            return Err(("model", "Answer required".into()));
        }
        Ok(())
    }
}

/// Insert (or replace) `providers.<id>` in `text`, preserving comments and formatting elsewhere.
/// An empty or unparsable document starts from the schema line instead of being discarded.
pub fn apply_provider(text: Option<&str>, provider: &CustomProvider) -> Result<String, String> {
    let base = match text {
        Some(t) if !t.trim().is_empty() && crate::config::parse_jsonc(t).is_some_and(|v| v.is_object()) => t.to_string(),
        _ => "{\n  \"$schema\": \"https://opencode.ai/config.json\"\n}\n".to_string(),
    };
    let segments = [Segment::Key("providers".into()), Segment::Key(provider.id.clone())];
    let updated = apply_modify(&base, &segments, Some(&provider.to_value()), &ModifyOptions::formatted())?;
    Ok(if updated.ends_with('\n') { updated } else { format!("{updated}\n") })
}

/// Write the provider into `<dir>/rally.json`, creating the directory and the file when missing.
/// Returns the path written.
pub fn write_provider(dir: &Path, provider: &CustomProvider) -> std::io::Result<PathBuf> {
    provider.validate().map_err(|(field, message)| std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{field}: {message}")))?;
    let path = dir.join("rally.json");
    let existing = std::fs::read_to_string(&path).ok();
    let text = apply_provider(existing.as_deref(), provider).map_err(std::io::Error::other)?;
    crate::util::paths::write_atomic(&path, text.as_bytes())?;
    // Provider entries are not secret, but the file sits next to ones that are; keep it owner-only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(path)
}

/// Whether a config file in `dir` declares at least one provider, without importing it.
/// Rally's own files come first; the opencode names are the read-only fallbacks rally also loads.
pub fn declares_providers(dir: &Path) -> bool {
    ["rally.json", "rally.jsonc", "opencode.json", "opencode.jsonc"].iter().any(|name| {
        std::fs::read_to_string(dir.join(name))
            .ok()
            .and_then(|t| crate::config::parse_jsonc(&t))
            .and_then(|v| v.get("providers").and_then(Value::as_object).map(|p| !p.is_empty()))
            .unwrap_or(false)
    })
}

/// `~` for the home prefix, so a hint fits in a dialog row.
fn tilde(path: &Path) -> String {
    let home = rally_util::Global::resolve().home;
    match path.strip_prefix(&home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The diagnostic shown under "Add a custom provider…" when no provider is configured but
/// opencode's own directory declares some: the user has the right config, in the directory rally
/// deliberately does not read, so telling them *where* is the whole fix. Empty when there is nothing
/// to explain (rally has providers of its own, or neither file declares any).
pub fn foreign_provider_hint(own: &Path, foreign: &Path) -> Vec<String> {
    if declares_providers(own) || !declares_providers(foreign) {
        return vec![];
    }
    vec![
        format!("No providers in {}", tilde(&own.join("rally.json"))),
        format!(
            "{} declares some: copy its \"providers\" block into rally's file",
            tilde(&foreign.join("opencode.json"))
        ),
    ]
}

/// [`foreign_provider_hint`] for the paths this machine uses.
pub fn provider_hint() -> Vec<String> {
    foreign_provider_hint(&crate::util::paths::config_dir(), &foreign_config_dir())
}

/// The "Add a custom provider…" form fields (`FormRun` shape).
pub fn form_fields() -> Vec<Value> {
    vec![
        json!({
            "key": "id", "type": "string", "title": "Provider ID", "required": true,
            "placeholder": "my-provider",
            "description": "Short id used in model references (provider/model). Letters, digits, - and _."
        }),
        json!({
            "key": "name", "type": "string", "title": "Display name", "required": true,
            "placeholder": "My Provider"
        }),
        json!({
            "key": "baseURL", "type": "string", "title": "Base URL", "required": true,
            "placeholder": "https://api.example.com/v1",
            "description": "OpenAI-compatible endpoint; include /v1 when the server expects it."
        }),
        json!({
            "key": "env", "type": "string", "title": "API key environment variable", "required": true,
            "placeholder": "MY_API_KEY",
            "description": "The variable holding the key. Export it before starting rally, or add it to your shell profile."
        }),
        json!({
            "key": "model", "type": "string", "title": "Model ID", "required": true,
            "placeholder": "gpt-4o-mini",
            "description": "The model id the endpoint expects."
        }),
    ]
}

/// The [`CustomProvider`] the form's answers describe.
pub fn from_answers(answer: &Map<String, Value>) -> CustomProvider {
    let get = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    CustomProvider {
        id: get("id"),
        name: get("name"),
        base_url: get("baseURL").trim_end_matches('/').to_string(),
        env: get("env"),
        model: get("model"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> CustomProvider {
        CustomProvider {
            id: "customseek".into(),
            name: "CustomSeek".into(),
            base_url: "https://customseek.test/v1".into(),
            env: "CUSTOMSEEK_API_KEY".into(),
            model: "chat-pro".into(),
        }
    }

    #[test]
    fn writes_a_provider_the_catalog_can_read() {
        let text = apply_provider(None, &provider()).unwrap();
        let v = crate::config::parse_jsonc(&text).unwrap();
        let p = &v["providers"]["customseek"];
        assert_eq!(p["name"], json!("CustomSeek"));
        assert_eq!(p["env"], json!(["CUSTOMSEEK_API_KEY"]));
        assert_eq!(p["package"], json!(OPENAI_COMPATIBLE));
        assert_eq!(p["settings"]["baseURL"], json!("https://customseek.test/v1"));
        assert_eq!(p["models"]["chat-pro"]["name"], json!("chat-pro"));
    }

    #[test]
    fn keeps_other_providers_and_comments() {
        let existing = "{\n  // keep me\n  \"model\": \"a/b\",\n  \"providers\": {\n    \"other\": {\"name\": \"Other\"}\n  }\n}\n";
        let text = apply_provider(Some(existing), &provider()).unwrap();
        assert!(text.contains("// keep me"), "{text}");
        let v = crate::config::parse_jsonc(&text).unwrap();
        assert_eq!(v["model"], json!("a/b"));
        assert_eq!(v["providers"]["other"]["name"], json!("Other"));
        assert_eq!(v["providers"]["customseek"]["name"], json!("CustomSeek"));
    }

    #[test]
    fn replaces_an_existing_entry_instead_of_duplicating_it() {
        let first = apply_provider(None, &provider()).unwrap();
        let mut renamed = provider();
        renamed.name = "Renamed".into();
        let text = apply_provider(Some(&first), &renamed).unwrap();
        assert_eq!(text.matches("\"customseek\"").count(), 1, "{text}");
        assert_eq!(crate::config::parse_jsonc(&text).unwrap()["providers"]["customseek"]["name"], json!("Renamed"));
    }

    #[test]
    fn rejects_values_that_cannot_be_written() {
        let mut p = provider();
        p.id = "has space".into();
        assert!(p.validate().is_err());
        p.id = "ok".into();
        p.env = "1BAD".into();
        assert!(p.validate().is_err());
        p.env = "GOOD".into();
        p.base_url = "ftp://x".into();
        assert!(p.validate().is_err());
        p.base_url = "https://x".into();
        assert!(p.validate().is_ok());
    }

    #[test]
    fn hints_only_when_opencode_declares_providers_and_rally_does_not() {
        let root = std::env::temp_dir().join(format!("rally-hint-{}", crate::util::id_body(false)));
        let own = root.join("rally");
        let foreign = root.join("opencode");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&foreign).unwrap();
        let write_foreign = |body: &str| std::fs::write(foreign.join("opencode.json"), body).unwrap();
        let write_own = |body: &str| std::fs::write(own.join("rally.json"), body).unwrap();

        // Nothing anywhere: nothing to explain.
        assert!(foreign_provider_hint(&own, &foreign).is_empty());
        // opencode has one, rally does not: explain where rally looks.
        write_foreign(r#"{"providers": {"100milionseek": {"name": "100MilionSeek"}}}"#);
        let hint = foreign_provider_hint(&own, &foreign);
        assert!(hint.iter().any(|l| l.contains(&own.join("rally.json").display().to_string())), "{hint:?}");
        assert!(hint.iter().any(|l| l.contains(&foreign.join("opencode.json").display().to_string())), "{hint:?}");
        // An empty `providers` object is not a declaration.
        write_foreign(r#"{"providers": {}}"#);
        assert!(foreign_provider_hint(&own, &foreign).is_empty());
        // Once rally has its own, the hint stops.
        write_foreign(r#"{"providers": {"x": {}}}"#);
        write_own(r#"{"providers": {"y": {}}}"#);
        assert!(foreign_provider_hint(&own, &foreign).is_empty());
        std::fs::remove_dir_all(&root).ok();
    }
}
