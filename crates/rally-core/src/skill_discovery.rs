//! Remote skill sources (`core/skill/discovery.ts`): `GET {url}/index.json` → `{skills:[{name, version?, files[]}]}`,
//! files downloaded to `{cache}/skills/{hash(base)}/{name}/`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use indexmap::IndexMap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;
use tokio::sync::OnceCell;

const SKILL_CONCURRENCY: usize = 4;
const FILE_CONCURRENCY: usize = 8;

#[derive(Deserialize)]
struct IndexSkill {
    name: String,
    version: Option<String>,
    files: Vec<String>,
}

#[derive(Deserialize)]
struct Index {
    skills: Vec<IndexSkill>,
}

pub fn is_safe_segment(value: &str) -> bool {
    !value.is_empty() && value != "." && value != ".." && !value.contains('/') && !value.contains('\\') && !value.contains('\0')
}

fn is_windows_absolute(value: &str) -> bool {
    let b = value.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':') || value.starts_with("\\\\")
}

pub fn is_safe_relative_path(value: &str) -> bool {
    !value.is_empty()
        && !value.contains('\\')
        && !value.contains('\0')
        && !value.contains('?')
        && !value.contains('#')
        && url::Url::parse(value).is_err()
        && !value.starts_with('/')
        && !is_windows_absolute(value)
        && value.split('/').all(|segment| {
            percent_encoding::percent_decode_str(segment).decode_utf8().is_ok_and(|s| is_safe_segment(&s))
        })
}

/// `path.resolve(root, rel)` lexically (no symlink resolution).
fn resolve(root: &Path, rel: &str) -> PathBuf {
    let mut out = root.to_path_buf();
    for c in Path::new(rel).components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(p) => out.push(p),
            _ => {}
        }
    }
    out
}

fn contains(parent: &Path, child: &Path) -> bool {
    child.starts_with(parent)
}

fn client() -> &'static reqwest::Client {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(rally_util::http::client);
    &CLIENT
}

/// GET with 2 transient retries (exponential 200 ms, jittered); non-2xx is an error.
async fn get(url: &str, json: bool) -> anyhow::Result<bytes::Bytes> {
    let mut attempt = 0u32;
    loop {
        let mut request = client().get(url);
        if json {
            request = request.header("accept", "application/json");
        }
        for (k, v) in rally_util::trace::headers() {
            request = request.header(k, v);
        }
        let result = match request.send().await {
            Ok(r) if r.status().is_success() => return Ok(r.bytes().await?),
            Ok(r) => anyhow::anyhow!("StatusCode: {}", r.status()),
            Err(e) => e.into(),
        };
        if attempt >= 2 {
            return Err(result);
        }
        let base = 200.0 * 2f64.powi(attempt as i32);
        let jitter = 0.8 + rand::random::<f64>() * 0.4;
        tokio::time::sleep(Duration::from_millis((base * jitter) as u64)).await;
        attempt += 1;
    }
}

async fn download(url: &str, destination: &Path) -> bool {
    if destination.exists() {
        return true;
    }
    let result = async {
        let body = get(url, false).await?;
        if let Some(parent) = destination.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(destination, &body).await?;
        anyhow::Ok(())
    }
    .await;
    match result {
        Ok(()) => true,
        Err(error) => {
            tracing::error!(url, error = %error, "failed to download skill file");
            false
        }
    }
}

fn has_entry(root: &Path, name: &str) -> bool {
    root.join("SKILL.md").exists() || root.join(format!("{name}.md")).exists()
}

/// `SkillDiscovery.pull`: download the source's skills, returning the skill directories that exist.
pub async fn pull(cache: &Path, url: &str) -> Vec<PathBuf> {
    let base = if url.ends_with('/') { url.to_string() } else { format!("{url}/") };
    let Ok(source) = url::Url::parse(&base) else { return Vec::new() };
    let Ok(index_url) = source.join("index.json") else { return Vec::new() };
    let index: Index = match get(index_url.as_str(), true).await.and_then(|b| Ok(serde_json::from_slice(&b)?)) {
        Ok(index) => index,
        Err(error) => {
            tracing::error!(url = %index_url, error = %error, "failed to fetch skill index");
            return Vec::new();
        }
    };
    let source_root = cache.join("skills").join(rally_util::hash::fast(&base));
    struct Plan {
        name: String,
        version: Option<String>,
        root: PathBuf,
        files: Vec<(String, PathBuf, String)>,
    }
    let plans: Vec<Plan> = index
        .skills
        .into_iter()
        .filter_map(|skill| {
            if !is_safe_segment(&skill.name) {
                return None;
            }
            if !skill.files.iter().any(|f| f == "SKILL.md" || *f == format!("{}.md", skill.name)) {
                return None;
            }
            let root = resolve(&source_root, &skill.name);
            if !contains(&source_root, &root) || root == source_root {
                return None;
            }
            let encoded = percent_encoding::utf8_percent_encode(&skill.name, URI_COMPONENT).to_string();
            let skill_url = source.join(&format!("{encoded}/")).ok()?;
            let files = skill
                .files
                .iter()
                .map(|file| {
                    if !is_safe_relative_path(file) {
                        return None;
                    }
                    let resource = skill_url.join(file).ok()?;
                    if resource.origin() != source.origin() {
                        return None;
                    }
                    let destination = resolve(&root, file);
                    if !contains(&root, &destination) || destination == root {
                        return None;
                    }
                    Some((resource.to_string(), destination, file.clone()))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(Plan { name: skill.name, version: skill.version, root, files })
        })
        .collect();

    let limit = Arc::new(tokio::sync::Semaphore::new(SKILL_CONCURRENCY));
    let tasks: Vec<_> = plans
        .into_iter()
        .map(|plan| {
            let limit = limit.clone();
            tokio::spawn(async move {
                let _permit = limit.acquire_owned().await.ok()?;
                let current = match &plan.version {
                    Some(_) => tokio::fs::read_to_string(plan.root.join(".opencode-version")).await.ok(),
                    None => None,
                };
                match &plan.version {
                    Some(version) if current.as_deref() != Some(version) => {
                        refresh(&plan.root, &plan.name, version, &plan.files).await
                    }
                    _ => {
                        let files = plan.files.iter().map(|(url, destination, _)| (url.clone(), destination.clone())).collect();
                        download_all(files).await;
                    }
                }
                has_entry(&plan.root, &plan.name).then_some(plan.root)
            })
        })
        .collect();
    let mut out = Vec::new();
    for task in tasks {
        if let Ok(Some(dir)) = task.await {
            out.push(dir);
        }
    }
    out
}

/// Download `(url, destination)` pairs with at most `FILE_CONCURRENCY` in flight; results in input order.
async fn download_all(files: Vec<(String, PathBuf)>) -> Vec<bool> {
    let limit = Arc::new(tokio::sync::Semaphore::new(FILE_CONCURRENCY));
    let tasks: Vec<_> = files
        .into_iter()
        .map(|(url, destination)| {
            let limit = limit.clone();
            tokio::spawn(async move {
                let _permit = limit.acquire_owned().await;
                download(&url, &destination).await
            })
        })
        .collect();
    let mut out = Vec::new();
    for task in tasks {
        out.push(task.await.unwrap_or(false));
    }
    out
}

/// Versioned atomic refresh: download into a staging directory, then swap it in place of the cached root.
async fn refresh(root: &Path, name: &str, version: &str, files: &[(String, PathBuf, String)]) {
    let token = uuid::Uuid::new_v4();
    let staging = PathBuf::from(format!("{}.tmp-{token}", root.display()));
    let backup = PathBuf::from(format!("{}.old-{token}", root.display()));
    let result = async {
        let downloaded = download_all(files.iter().map(|(url, _, file)| (url.clone(), resolve(&staging, file))).collect()).await;
        if !downloaded.iter().all(|d| *d) || !has_entry(&staging, name) {
            return anyhow::Ok(());
        }
        tokio::fs::write(staging.join(".opencode-version"), version).await?;
        let cached = root.exists();
        if cached {
            tokio::fs::rename(root, &backup).await?;
        }
        if let Err(error) = tokio::fs::rename(&staging, root).await {
            if cached {
                let _ = tokio::fs::rename(&backup, root).await;
            }
            return Err(error.into());
        }
        if cached {
            let _ = tokio::fs::remove_dir_all(&backup).await;
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        tracing::error!(skill = name, error = %error, "failed to refresh skill");
    }
    let _ = tokio::fs::remove_dir_all(&staging).await;
}

/// `encodeURIComponent` set.
const URI_COMPONENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

type Pulled = Arc<OnceCell<Vec<PathBuf>>>;
static PULLED: LazyLock<Mutex<HashMap<String, Pulled>>> = LazyLock::new(Default::default);

/// `pull` once per URL per process (sessions re-select every step; the network fetch happens on first use).
pub async fn pull_cached(cache: &Path, url: &str) -> Vec<PathBuf> {
    let cell = PULLED.lock().entry(url.to_string()).or_default().clone();
    cell.get_or_init(|| pull(cache, url)).await.clone()
}

// ---------- MCP skills (upstream #66201, #66210, #66220, #66731) ----------

/// Frontmatter of a skill listed by an MCP server through the `io.modelcontextprotocol/skills` extension.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSkillFrontmatter {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSkillResource {
    pub uri: String,
    pub size: u64,
    pub digest: String,
}

/// A server either lists its files (with sizes and digests to check on read) or serves them dynamically,
/// in which case there is nothing safe to register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpResources {
    Listed(Vec<McpSkillResource>),
    Dynamic,
}

impl Serialize for McpResources {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Listed(items) => items.serialize(serializer),
            Self::Dynamic => serializer.serialize_str("dynamic"),
        }
    }
}

impl<'de> Deserialize<'de> for McpResources {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        if value.as_str() == Some("dynamic") {
            return Ok(Self::Dynamic);
        }
        let items: Vec<McpSkillResource> = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(Self::Listed(items))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSkillEntry {
    pub uri: String,
    pub frontmatter: McpSkillFrontmatter,
    pub resources: McpResources,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpSkillRejection {
    Dynamic,
    NoManifest,
}

/// A listed skill that can be registered: its files are known by relative path and digest before any of
/// them is read, and `version` changes whenever any listed file does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpSkill {
    pub server: String,
    pub entry: McpSkillEntry,
    pub name: String,
    pub description: String,
    /// Digest of `SKILL.md`, used to check the body when it is loaded.
    pub manifest: String,
    /// Other files by safe path relative to the skill folder, with their digests.
    pub files: BTreeMap<String, String>,
    pub version: String,
}

/// `McpSkillPlugin.parseEntry`: reject dynamic skills and skills without a listed `SKILL.md`, and
/// leave out files outside the skill's folder or with unsafe paths.
pub fn parse_mcp_skill(server: &str, entry: McpSkillEntry) -> Result<McpSkill, McpSkillRejection> {
    let listed = match &entry.resources {
        McpResources::Dynamic => return Err(McpSkillRejection::Dynamic),
        McpResources::Listed(listed) => listed,
    };
    let root = match entry.uri.rsplit_once('/') {
        Some((parent, _)) => format!("{parent}/"),
        None => String::new(),
    };
    let mut manifest = None;
    let mut files = BTreeMap::new();
    for resource in listed {
        let Some(relative) = resource.uri.strip_prefix(&root) else { continue };
        if !is_safe_relative_path(relative) {
            continue;
        }
        if relative == "SKILL.md" {
            manifest = Some(resource.digest.clone());
        } else {
            files.insert(relative.to_string(), resource.digest.clone());
        }
    }
    let manifest = manifest.ok_or(McpSkillRejection::NoManifest)?;
    Ok(McpSkill {
        server: server.into(),
        name: entry.frontmatter.name.clone(),
        description: entry.frontmatter.description.clone(),
        version: mcp_skill_version(server, &entry),
        entry,
        manifest,
        files,
    })
}

/// `Hash.sha256` over length-prefixed parts: server, skill URI, then every listed `uri digest` sorted,
/// so listing order never changes the version but any file does.
pub fn mcp_skill_version(server: &str, entry: &McpSkillEntry) -> String {
    let mut parts = vec![server.to_string(), entry.uri.clone()];
    if let McpResources::Listed(listed) = &entry.resources {
        let mut files: Vec<String> = listed.iter().map(|r| format!("{} {}", r.uri, r.digest)).collect();
        files.sort();
        parts.extend(files);
    }
    let joined: String = parts
        .into_iter()
        .map(|part| format!("{}:{}", part.encode_utf16().count(), part))
        .collect();
    format!("sha256:{}", hex::encode(sha2::Sha256::digest(joined.as_bytes())))
}

fn short_hash(value: &str) -> String {
    hex::encode(sha2::Sha256::digest(value.as_bytes()))[..8].to_string()
}

/// The folder part of a skill URI, without scheme or trailing `SKILL.md`.
fn skill_uri_segments(uri: &str) -> Vec<String> {
    let without_scheme = match uri.split_once("://") {
        Some((_, rest)) => rest,
        None => uri,
    };
    without_scheme
        .strip_suffix("/SKILL.md")
        .unwrap_or(without_scheme)
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect()
}

/// `ids()` in `plugin/mcp-skill.ts`: `<server>:<name>` normally; same-named skills of one server are
/// told apart by the trailing path segments that differ (joined with `.`, which a skill name cannot
/// contain), or by a short hash when their paths never differ. None is silently dropped.
pub fn mcp_skill_ids(skills: &[McpSkill]) -> Vec<(String, McpSkill)> {
    let mut groups: IndexMap<String, Vec<usize>> = IndexMap::new();
    for (index, skill) in skills.iter().enumerate() {
        groups.entry(format!("{}:{}", skill.server, skill.name)).or_default().push(index);
    }
    let mut out = Vec::new();
    for (base, indexes) in groups {
        if indexes.len() == 1 {
            out.push((base, skills[indexes[0]].clone()));
            continue;
        }
        let segments: Vec<Vec<String>> = indexes.iter().map(|i| skill_uri_segments(&skills[*i].entry.uri)).collect();
        let longest = segments.iter().map(Vec::len).max().unwrap_or(0);
        let mut labels: Option<Vec<String>> = None;
        for count in 2..=longest {
            let candidate: Vec<String> = segments
                .iter()
                .map(|parts| parts.iter().skip(parts.len().saturating_sub(count)).cloned().collect::<Vec<_>>().join("."))
                .collect();
            let unique = candidate.iter().collect::<std::collections::HashSet<_>>().len() == candidate.len();
            if unique {
                labels = Some(candidate);
                break;
            }
        }
        let labels = labels.unwrap_or_else(|| {
            segments
                .iter()
                .enumerate()
                .map(|(position, parts)| format!("{}.{}", parts.join("."), short_hash(&skills[indexes[position]].entry.uri)))
                .collect()
        });
        for (position, index) in indexes.iter().enumerate() {
            out.push((format!("{}:{}", skills[*index].server, labels[position]), skills[*index].clone()));
        }
    }
    out
}

/// A skill addressed only by URI, as in `docs:skill://acme/billing/refunds/SKILL.md`.
pub fn parse_skill_address(value: &str) -> Option<(String, String)> {
    let (server, uri) = value.split_once(':')?;
    if server.is_empty() || !uri.ends_with("/SKILL.md") {
        return None;
    }
    let (scheme, rest) = uri.split_once(':')?;
    if scheme.is_empty()
        || !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        || rest.is_empty()
    {
        return None;
    }
    Some((server.to_string(), uri.to_string()))
}

/// Virtual file URI of a skill that lives on a server rather than on disk.
pub fn virtual_skill_uri(id: &str, file: &str) -> String {
    format!("skill://{id}/{file}")
}

/// Permission resources checked when loading a skill: both the id and its exact version, saving only
/// the version so a changed skill is asked about again (upstream `Skill.approval`).
pub fn mcp_approval_resources(id: &str, version: &str) -> (Vec<String>, Vec<String>) {
    let versioned = format!("{id}@{version}");
    (vec![id.to_string(), versioned.clone()], vec![versioned])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn relative_path_safety() {
        assert!(is_safe_relative_path("SKILL.md"));
        assert!(is_safe_relative_path("scripts/run.sh"));
        assert!(!is_safe_relative_path("../x"));
        assert!(!is_safe_relative_path("a/%2e%2e/b"));
        assert!(!is_safe_relative_path("/etc/passwd"));
        assert!(!is_safe_relative_path("C:/x"));
        assert!(!is_safe_relative_path("https://evil/x"));
        assert!(!is_safe_relative_path("a?b"));
        assert!(!is_safe_relative_path("a//b"));
    }

    #[tokio::test]
    async fn pulls_index() {
        use axum::{routing::get, Router};
        let app = Router::new()
            .route(
                "/s/index.json",
                get(|| async {
                    r#"{"skills":[{"name":"demo","version":"1","files":["SKILL.md","ref/a.txt"]},{"name":"bad","files":["x.md"]},{"name":"evil","files":["SKILL.md","../x"]}]}"#
                }),
            )
            .route("/s/demo/SKILL.md", get(|| async { "---\nname: demo\ndescription: d\n---\nbody" }))
            .route("/s/demo/ref/a.txt", get(|| async { "a" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let cache = tempfile::tempdir().unwrap();
        let dirs = pull(cache.path(), &format!("http://{addr}/s")).await;
        assert_eq!(dirs.len(), 1);
        assert!(dirs[0].ends_with("demo"));
        assert_eq!(std::fs::read_to_string(dirs[0].join(".opencode-version")).unwrap(), "1");
        assert_eq!(std::fs::read_to_string(dirs[0].join("ref/a.txt")).unwrap(), "a");
        // Same version: cached files are reused.
        assert_eq!(pull(cache.path(), &format!("http://{addr}/s")).await, dirs);
    }

    fn mcp_entry(uri: &str, name: &str, resources: Vec<(&str, &str)>) -> McpSkillEntry {
        serde_json::from_value(json!({
            "uri": uri,
            "frontmatter": { "name": name, "description": format!("{name} description") },
            "resources": resources.into_iter().map(|(uri, digest)| json!({ "uri": uri, "digest": digest, "size": 1 })).collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    #[test]
    fn mcp_entry_keeps_only_safe_files_inside_the_skill() {
        let root = "skill://acme/pdf/";
        let entry = mcp_entry(
            &format!("{root}SKILL.md"),
            "pdf",
            vec![
                (&format!("{root}SKILL.md"), "sha256:manifest"),
                (&format!("{root}references/FORMS.md"), "sha256:forms"),
                ("skill://acme/other/x.md", "sha256:outside"),
                (&format!("{root}%2e%2e/secret"), "sha256:unsafe"),
            ],
        );
        let skill = parse_mcp_skill("team", entry).unwrap();
        assert_eq!(skill.manifest, "sha256:manifest");
        assert_eq!(skill.files.len(), 1);
        assert_eq!(skill.files["references/FORMS.md"], "sha256:forms");
        assert_eq!(skill.description, "pdf description");
    }

    #[test]
    fn mcp_version_depends_on_server_uri_and_every_file_but_not_order() {
        let files = vec![("skill://acme/pdf/SKILL.md", "sha256:m"), ("skill://acme/pdf/a.md", "sha256:a")];
        let first = parse_mcp_skill("team", mcp_entry("skill://acme/pdf/SKILL.md", "pdf", files.clone())).unwrap();
        let reordered: Vec<_> = files.iter().rev().cloned().collect();
        let second = parse_mcp_skill("team", mcp_entry("skill://acme/pdf/SKILL.md", "pdf", reordered)).unwrap();
        assert_eq!(first.version, second.version);
        assert!(first.version.starts_with("sha256:"));
        assert_eq!(first.version.len(), "sha256:".len() + 64);
        let changed = parse_mcp_skill(
            "team",
            mcp_entry("skill://acme/pdf/SKILL.md", "pdf", vec![files[0], ("skill://acme/pdf/a.md", "sha256:new")]),
        )
        .unwrap();
        assert_ne!(first.version, changed.version);
        let other_server = parse_mcp_skill("other", mcp_entry("skill://acme/pdf/SKILL.md", "pdf", files)).unwrap();
        assert_ne!(first.version, other_server.version);
    }

    #[test]
    fn mcp_rejects_dynamic_and_manifestless_skills() {
        let entry: McpSkillEntry = serde_json::from_value(json!({
            "uri": "skill://acme/live/SKILL.md",
            "frontmatter": { "name": "live", "description": "Generated" },
            "resources": "dynamic",
        }))
        .unwrap();
        assert_eq!(parse_mcp_skill("team", entry), Err(McpSkillRejection::Dynamic));
        let entry = mcp_entry("skill://acme/pdf/SKILL.md", "pdf", vec![("skill://acme/pdf/a.md", "sha256:a")]);
        assert_eq!(parse_mcp_skill("team", entry), Err(McpSkillRejection::NoManifest));
    }

    #[test]
    fn mcp_ids_tell_same_named_skills_apart() {
        let skill = |uri: &str| parse_mcp_skill("docs", mcp_entry(uri, "refunds", vec![(uri, "sha256:m")])).unwrap();
        let skills = vec![
            skill("skill://acme/billing/refunds/SKILL.md"),
            skill("skill://acme/support/refunds/SKILL.md"),
        ];
        let ids = mcp_skill_ids(&skills);
        assert_eq!(ids.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["docs:billing.refunds", "docs:support.refunds"]);
        // Two paths that never differ still get distinct ids rather than one replacing the other.
        let twin = vec![
            skill("skill://acme/x/SKILL.md"),
            parse_mcp_skill("docs", mcp_entry("mcp://acme/x/SKILL.md", "refunds", vec![("mcp://acme/x/SKILL.md", "sha256:m")])).unwrap(),
        ];
        let ids = mcp_skill_ids(&twin);
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0].0, ids[1].0);
    }

    #[test]
    fn mcp_address_and_versioned_approval() {
        assert_eq!(
            parse_skill_address("docs:skill://acme/billing/refunds/SKILL.md"),
            Some(("docs".into(), "skill://acme/billing/refunds/SKILL.md".into()))
        );
        assert_eq!(parse_skill_address("docs:just-a-name"), None);
        assert_eq!(parse_skill_address("docs:skill://x/SKILL.txt"), None);
        assert_eq!(virtual_skill_uri("team:deploy", "scripts/run.sh"), "skill://team:deploy/scripts/run.sh");
        let (resources, save) = mcp_approval_resources("team:deploy", "sha256:abc");
        assert_eq!(resources, vec!["team:deploy".to_string(), "team:deploy@sha256:abc".to_string()]);
        assert_eq!(save, vec!["team:deploy@sha256:abc".to_string()]);
    }
}
