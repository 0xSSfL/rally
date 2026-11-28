//! MCP Skills extension (`io.modelcontextprotocol/skills`, SEP-2640; upstream `mcp/skill.ts` and
//! `@modelcontextprotocol/client/ext/skills`). A server lists skills with `skills/list`, confirms an
//! unlisted one by URI with `skills/get`, and serves their files as resources. Nothing is read until
//! a skill or one of its files is used, and every read is checked against the listed size and digest.

use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;

/// The extension capability key a client declares and a server offers.
pub const SKILLS_EXTENSION: &str = "io.modelcontextprotocol/skills";
pub const SKILLS_LIST: &str = "skills/list";
pub const SKILLS_GET: &str = "skills/get";
pub const MANIFEST: &str = "SKILL.md";

/// Whether this process declares the MCP Skills extension. Set from rally's `mcp_skills` flag when a
/// location's MCP service is built; connections read it at handshake time.
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_enabled(value: bool) {
    ENABLED.store(value, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillFrontmatter {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillResource {
    pub uri: String,
    pub size: u64,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resources {
    Listed(Vec<SkillResource>),
    Dynamic,
}

impl Serialize for Resources {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Listed(items) => items.serialize(serializer),
            Self::Dynamic => serializer.serialize_str("dynamic"),
        }
    }
}

impl<'de> Deserialize<'de> for Resources {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if value.as_str() == Some("dynamic") {
            return Ok(Self::Dynamic);
        }
        let items: Vec<SkillResource> = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(Self::Listed(items))
    }
}

/// One entry as listed by a server. `frontmatter` is what the client checks `SKILL.md` against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    pub uri: String,
    pub frontmatter: SkillFrontmatter,
    pub resources: Resources,
}

/// `SkillsClient.list` with `skipInvalid`: keep the entries that decode, return the rest for logging.
pub fn parse_list(result: &Value) -> (Vec<Skill>, Vec<Value>) {
    let Some(items) = result.get("skills").and_then(Value::as_array) else { return (Vec::new(), Vec::new()) };
    let mut skills = Vec::new();
    let mut invalid = Vec::new();
    for item in items {
        match serde_json::from_value::<Skill>(item.clone()) {
            Ok(skill) => skills.push(skill),
            Err(_) => invalid.push(item.clone()),
        }
    }
    (skills, invalid)
}

/// `skills/get` answers `{ skill }`, so an address can be confirmed without reading any file.
pub fn parse_get(result: &Value) -> Option<Skill> {
    result.get("skill").cloned().and_then(|v| serde_json::from_value(v).ok())
}

/// `resources/read` answers `{ contents: [{ uri, text?, blob? }] }`.
pub fn read_result_text(result: &Value) -> Option<String> {
    let content = result.get("contents")?.as_array()?.first()?;
    if let Some(text) = content.get("text").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    let blob = content.get("blob").and_then(Value::as_str)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(blob).ok()?;
    String::from_utf8(bytes).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    /// The file was not listed by the server.
    Unlisted,
    Size,
    Digest,
    /// `SKILL.md`'s frontmatter did not match the listed entry.
    Frontmatter,
}

/// Check a served file against what the server listed before handing it to the model.
pub fn verify(bytes: &[u8], listed: &SkillResource, frontmatter: Option<&SkillFrontmatter>) -> Result<(), VerifyError> {
    if bytes.len() as u64 != listed.size {
        return Err(VerifyError::Size);
    }
    let digest = listed.digest.strip_prefix("sha256:").unwrap_or(&listed.digest);
    if hex::encode(sha2::Sha256::digest(bytes)) != digest {
        return Err(VerifyError::Digest);
    }
    if let Some(expected) = frontmatter {
        let text = std::str::from_utf8(bytes).map_err(|_| VerifyError::Frontmatter)?;
        if frontmatter_of(text) != Some((expected.name.as_str(), expected.description.as_str())) {
            return Err(VerifyError::Frontmatter);
        }
    }
    Ok(())
}

/// The `name` and `description` of a `SKILL.md` body, when its frontmatter is present and well-formed.
pub fn frontmatter_of(text: &str) -> Option<(&str, &str)> {
    let body = text.strip_prefix("---\n")?;
    let end = body.find("\n---")?;
    let mut name = None;
    let mut description = None;
    for line in body[..end].lines() {
        let (key, value) = line.split_once(':')?;
        let value = value.trim().trim_matches('"');
        match key.trim() {
            "name" => name = Some(value),
            "description" => description = Some(value),
            _ => {}
        }
    }
    Some((name?, description?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn skill() -> Skill {
        serde_json::from_value(json!({
            "uri": "skill://acme/pdf/SKILL.md",
            "frontmatter": { "name": "pdf", "description": "PDFs" },
            "resources": [{ "uri": "skill://acme/pdf/SKILL.md", "digest": "sha256:abc", "size": 3 }],
        }))
        .unwrap()
    }

    #[test]
    fn handshake_flag_defaults_off_and_can_be_flipped() {
        let before = enabled();
        set_enabled(true);
        assert!(enabled());
        set_enabled(false);
        assert!(!enabled());
        set_enabled(before);
    }

    #[test]
    fn list_skips_invalid_entries() {
        let (skills, invalid) = parse_list(&json!({ "skills": [skill(), { "uri": "x" }, "bad"] }));
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].frontmatter.name, "pdf");
        assert_eq!(invalid.len(), 2);
        assert_eq!(parse_list(&json!({})), (vec![], vec![]));
    }

    #[test]
    fn get_confirms_an_unlisted_skill() {
        let confirmed = parse_get(&json!({ "skill": skill() })).unwrap();
        assert_eq!(confirmed.uri, "skill://acme/pdf/SKILL.md");
        assert_eq!(parse_get(&json!({})), None);
    }

    #[test]
    fn reads_text_and_blob_resources() {
        assert_eq!(read_result_text(&json!({ "contents": [{ "uri": "u", "text": "hello" }] })).as_deref(), Some("hello"));
        let blob = base64::engine::general_purpose::STANDARD.encode("hello");
        assert_eq!(read_result_text(&json!({ "contents": [{ "uri": "u", "blob": blob }] })).as_deref(), Some("hello"));
        assert_eq!(read_result_text(&json!({ "contents": [] })), None);
    }

    #[test]
    fn verifies_size_digest_and_frontmatter() {
        let body = "---\nname: pdf\ndescription: PDFs\n---\nbody";
        let digest = format!("sha256:{}", hex::encode(sha2::Sha256::digest(body.as_bytes())));
        let listed = SkillResource { uri: "skill://acme/pdf/SKILL.md".into(), size: body.len() as u64, digest };
        let expected = skill().frontmatter;
        assert_eq!(verify(body.as_bytes(), &listed, Some(&expected)), Ok(()));
        let wrong_size = SkillResource { size: 1, ..listed.clone() };
        assert_eq!(verify(body.as_bytes(), &wrong_size, None), Err(VerifyError::Size));
        let wrong_digest = SkillResource { digest: "sha256:00".into(), ..listed.clone() };
        assert_eq!(verify(body.as_bytes(), &wrong_digest, None), Err(VerifyError::Digest));
        let other = SkillFrontmatter { name: "other".into(), description: "PDFs".into() };
        assert_eq!(verify(body.as_bytes(), &listed, Some(&other)), Err(VerifyError::Frontmatter));
        assert_eq!(frontmatter_of(body), Some(("pdf", "PDFs")));
        assert_eq!(frontmatter_of("# no frontmatter"), None);
    }
}
