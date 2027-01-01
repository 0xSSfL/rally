//! `skill` (`core/src/tool/plugin/skill.ts`, `core/src/skill.ts`).

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::host::SkillInfo;
use crate::tool::{DefinitionContext, ErrorCause, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode, meta};
use crate::util::js;

pub const DESCRIPTION: &str = "Load a specialized skill's instructions and resources into the current conversation when the task at hand matches its description.\n\nThe skill ID must match an available skill or a skill explicitly referenced by the user.";

/// `Skill.isUri`: a skill that lives in memory rather than on disk.
pub fn is_uri(path: &Path) -> bool {
    path.to_string_lossy().starts_with("skill://")
}

/// `Skill.uri(id, file)`.
pub fn uri(id: &str, file: Option<&str>) -> String {
    match file {
        Some(file) => format!("skill://{id}/{file}"),
        None => format!("skill://{id}"),
    }
}

/// The skill's base directory: `skill://<id>` for an in-memory skill, else its file's folder.
fn directory(skill: &SkillInfo) -> String {
    if is_uri(&skill.path) { uri(&skill.id, None) } else { crate::util::dirname(&skill.path).to_string_lossy().into_owned() }
}

/// `Skill.toModelOutput`.
pub fn to_model_output(skill: &SkillInfo, files: &[String]) -> String {
    let directory = directory(skill);
    let mut lines = vec![
        format!("<skill_content name=\"{}\">", skill.name),
        format!("# Skill: {}", skill.name),
        String::new(),
        js::trim(&skill.content).to_string(),
        String::new(),
        format!("Base directory for this skill: {directory}"),
        "Relative paths in this skill (e.g., scripts/, reference/) are relative to this base directory.".into(),
        "Note: file list is sampled.".into(),
        String::new(),
        "<skill_files>".into(),
    ];
    lines.extend(files.iter().map(|f| format!("<file>{f}</file>")));
    lines.push("</skill_files>".into());
    lines.push("</skill_content>".into());
    lines.join("\n")
}

/// Scan caps: the listing is sampled to 10 files anyway, so a huge or
/// hostile skill tree must not turn `prepare` into an unbounded walk.
const MAX_SCAN_ENTRIES: usize = 10_000;
const MAX_SCAN_DEPTH: usize = 16;

/// Collect the skill's own files under `dir`. A skill directory is
/// untrusted input: symlinks are never followed (a linked dir would
/// pull outside files into the listing, and a cycle back to the root
/// would recurse until path-length errors), and the walk is capped by
/// entries visited and depth. Iterative, so depth cannot overflow the
/// stack either.
fn scan_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut stack: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 0)];
    let mut visited = 0usize;
    while let Some((current, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            if visited > MAX_SCAN_ENTRIES {
                return;
            }
            // DirEntry::metadata is symlink_metadata: it does not
            // follow links, so a symlinked dir or file is skipped.
            let Ok(metadata) = entry.metadata() else { continue };
            if metadata.file_type().is_symlink() {
                continue;
            }
            let path = entry.path();
            if metadata.is_dir() {
                if depth < MAX_SCAN_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if metadata.is_file() {
                out.push(path);
            }
        }
    }
}

/// `Skill.prepare`: `{directory, output}`. An in-memory skill lists up to 10 of its virtual files as URIs.
pub fn prepare(skill: &SkillInfo) -> (String, String) {
    if is_uri(&skill.path) {
        let mut files: Vec<&str> = skill.files.iter().map(|(file, _)| file.as_str()).filter(|file| *file != "SKILL.md").collect();
        files.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        let files: Vec<String> = files.into_iter().take(10).map(|file| uri(&skill.id, Some(file))).collect();
        return (directory(skill), to_model_output(skill, &files));
    }
    let directory = crate::util::dirname(&skill.path);
    let mut files: Vec<String> = Vec::new();
    if skill.path.file_name().is_some_and(|n| n == "SKILL.md") {
        let mut found = Vec::new();
        scan_files(&directory, &mut found);
        files = found
            .into_iter()
            .filter(|f| f.file_name().is_none_or(|n| n != "SKILL.md"))
            .map(|f| f.to_string_lossy().into_owned())
            .collect();
        files.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        files.truncate(10);
    }
    (directory.to_string_lossy().into_owned(), to_model_output(skill, &files))
}

/// Metadata core attaches to an MCP skill's virtual path so a tool can approve it per version and
/// load its manifest on demand without a host method change.
#[derive(Deserialize)]
struct McpMeta {
    server: String,
    version: String,
    uri: String,
    #[allow(dead_code)]
    files: Vec<String>,
}

fn mcp_meta(skill: &SkillInfo) -> Option<McpMeta> {
    let path = skill.path.to_string_lossy();
    let (_, encoded) = path.split_once('#')?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Whether this skill is served by an MCP server (and so its files must be read from there).
pub(crate) fn is_mcp(skill: &SkillInfo) -> bool {
    mcp_meta(skill).is_some()
}

/// `Skill.approval`: a versioned MCP skill is approved once per version, not once forever.
fn approval(skill: &SkillInfo) -> (Vec<String>, Option<Vec<String>>) {
    match mcp_meta(skill) {
        Some(meta) => {
            let versioned = format!("{}@{}", skill.id, meta.version);
            (vec![skill.id.clone(), versioned.clone()], Some(vec![versioned]))
        }
        None => (vec![skill.id.clone()], Some(vec![skill.id.clone()])),
    }
}

/// `resources/read` answers `{contents:[{text}|{blob}]}`; an MCP skill's files are served this way.
fn mcp_content(value: &Value) -> Option<String> {
    let part = value.get("contents")?.as_array()?.first()?;
    if let Some(text) = part.get("text").and_then(Value::as_str) {
        return Some(text.to_string());
    }
    let blob = part.get("blob").and_then(Value::as_str)?;
    String::from_utf8(base64::engine::general_purpose::STANDARD.decode(blob).ok()?).ok()
}

async fn load_content(skill: &SkillInfo, ctx: &ToolContext) -> Result<String, String> {
    if !skill.content.is_empty() {
        return Ok(skill.content.clone());
    }
    let meta = mcp_meta(skill).ok_or_else(|| "skill has no content".to_string())?;
    let value = ctx
        .host
        .mcp_read_resource(&meta.server, &meta.uri)
        .await?
        .ok_or_else(|| format!("MCP server \"{}\" did not serve {}", meta.server, meta.uri))?;
    mcp_content(&value).ok_or_else(|| format!("MCP server \"{}\" served an unreadable file", meta.server))
}

/// A skill named only by its manifest URI, as in `docs:skill://acme/billing/refunds/SKILL.md` (#66220).
fn parse_address(value: &str) -> Option<(&str, &str)> {
    let (server, uri) = value.split_once(':')?;
    let (_, rest) = uri.split_once(':')?;
    (!server.is_empty() && !rest.is_empty() && uri.ends_with("/SKILL.md")).then_some((server, uri))
}

fn address_id(server: &str, uri: &str) -> String {
    let segments: Vec<&str> = uri
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(uri)
        .trim_end_matches("/SKILL.md")
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let label = if segments.len() > 2 { segments[1..].join(".") } else { segments.last().copied().unwrap_or("skill").to_string() };
    format!("{server}:{label}")
}

#[derive(Deserialize)]
struct Input {
    id: String,
}

pub struct SkillTool;

#[async_trait]
impl Tool for SkillTool {
    fn name(&self) -> &str {
        "skill"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::ReadOnly }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("skill", DESCRIPTION, include_str!("../../schemas/skill.json"))
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: Input = decode(input)?;
        let leaf = format!("Unable to load skill {}", input.id);
        let mut skill = match ctx.host.get_skill(&input.id).await {
            Ok(Some(skill)) => skill,
            Ok(None) => {
                // Confirm an unlisted skill through `skills/get` via the host's MCP service.
                match ctx.host.resolve_skill(&input.id).await {
                    Ok(Some(resolved)) => resolved,
                    Ok(None) => {
                        // Hosts without an MCP service can still read a URI the server serves as a resource.
                        let Some((server, uri)) = parse_address(&input.id) else { return Err(ToolError::new(leaf)) };
                        let value = match ctx.host.mcp_read_resource(server, uri).await {
                            Ok(Some(value)) => value,
                            Ok(None) => return Err(ToolError::new(leaf)),
                            Err(m) => return Err(ToolError::with_cause(leaf.clone(), ErrorCause::Error(m))),
                        };
                        let Some(content) = mcp_content(&value) else { return Err(ToolError::new(leaf)) };
                        let id = address_id(server, uri);
                        SkillInfo {
                            id: id.clone(),
                            name: id,
                            description: None,
                            path: PathBuf::from(uri),
                            content,
                            files: Vec::new(),
                        }
                    }
                    Err(m) => return Err(ToolError::with_cause(leaf, ErrorCause::Error(m))),
                }
            }
            Err(m) => return Err(ToolError::with_cause(leaf, ErrorCause::Error(m))),
        };
        let (resources, save) = approval(&skill);
        super::assert(&ctx, "skill", resources, save, None).await.map_err(super::perm(leaf.clone()))?;
        skill.content = load_content(&skill, &ctx).await.map_err(|m| ToolError::with_cause(leaf, ErrorCause::Error(m)))?;
        let (directory, output) = prepare(&skill);
        Ok(ToolResult::text(output.clone())
            .with_output(json!({"directory": directory, "content": output}))
            .with_metadata(meta(vec![("name", json!(skill.name)), ("directory", json!(directory))])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use crate::ToolHost;
    use std::sync::Arc;

    /// skill.test.ts "stores virtual skill files ... and prepares skill:// output without disk scans" (#60921).
    #[test]
    fn prepares_in_memory_skills() {
        let files = vec![("SKILL.md".into(), "ignored".into()), ("references/b.md".into(), "B".into()), ("references/a.md".into(), "A".into())];
        let skill = SkillInfo { id: "review".into(), name: "Review".into(), description: None, path: "skill://review/SKILL.md".into(), content: "Body".into(), files };
        let (directory, output) = prepare(&skill);
        assert_eq!(directory, "skill://review");
        assert_eq!(output, to_model_output(&skill, &["skill://review/references/a.md".into(), "skill://review/references/b.md".into()]));
        assert!(output.contains("Base directory for this skill: skill://review\n"));
        let builtin = SkillInfo { files: vec![], path: "skill://rally/SKILL.md".into(), id: "rally".into(), ..skill };
        assert!(prepare(&builtin).1.ends_with("<skill_files>\n</skill_files>\n</skill_content>"));
    }

    fn mcp_skill() -> SkillInfo {
        let meta = json!({
            "server": "docs",
            "version": "sha256:abc",
            "uri": "skill://acme/deploy/SKILL.md",
            "files": ["scripts/run.sh"],
        });
        let encoded = base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(&meta).unwrap());
        SkillInfo {
            id: "docs:deploy".into(),
            name: "docs:deploy".into(),
            description: Some("Deploy".into()),
            path: format!("skill://docs:deploy/SKILL.md#{encoded}").into(),
            content: String::new(),
            files: vec![("scripts/run.sh".into(), String::new())],
        }
    }

    // #66731: the version travels with the skill, so approving one version does not approve the next.
    #[test]
    fn mcp_skills_are_approved_once_per_version() {
        let skill = mcp_skill();
        assert_eq!(approval(&skill), (
            vec!["docs:deploy".to_string(), "docs:deploy@sha256:abc".to_string()],
            Some(vec!["docs:deploy@sha256:abc".to_string()]),
        ));
        let local = SkillInfo { path: "/skills/deploy/SKILL.md".into(), ..skill };
        assert_eq!(approval(&local), (vec!["docs:deploy".to_string()], Some(vec!["docs:deploy".to_string()])));
    }

    struct ResolveHost {
        /// The skill `skills/get` confirms for an unlisted address.
        resolved: SkillInfo,
    }

    #[async_trait]
    impl ToolHost for ResolveHost {
        async fn ask_permission(&self, _request: crate::host::PermissionRequest) -> Result<(), crate::host::PermissionError> {
            Ok(())
        }

        async fn get_skill(&self, _id: &str) -> Result<Option<SkillInfo>, String> {
            Ok(None)
        }

        async fn resolve_skill(&self, _id: &str) -> Result<Option<SkillInfo>, String> {
            Ok(Some(self.resolved.clone()))
        }

        async fn mcp_read_resource(&self, _server: &str, _uri: &str) -> Result<Option<Value>, String> {
            Ok(Some(json!({"contents": [{"text": "# Confirmed skill\n"}]})))
        }
    }

    fn test_context(host: ResolveHost) -> ToolContext {
        let dir = std::path::Path::new("/tmp");
        let mut global = rally_util::Global::resolve();
        global.data = dir.join(".data");
        global.bin = dir.join(".bin");
        global.home = dir.join(".home");
        ToolContext {
            session_id: "ses_test".into(),
            message_id: "msg_test".into(),
            call_id: "call_1".into(),
            agent: "build".into(),
            directory: dir.to_path_buf(),
            worktree: dir.to_path_buf(),
            project_id: "prj".into(),
            workspace_id: None,
            global: Arc::new(global),
            cancel: tokio_util::sync::CancellationToken::new(),
            stop: Default::default(),
            progress: Arc::new(|_| {}),
            config: Arc::new(crate::tool::ToolConfig::default()),
            host: Arc::new(host),
        }
    }

    #[tokio::test]
    async fn loads_a_skill_confirmed_only_by_its_uri() {
        use crate::tool::Tool;
        let resolved = mcp_skill();
        let result = SkillTool
            .execute(json!({"id": "docs:skill://acme/deploy/SKILL.md"}), test_context(ResolveHost { resolved }))
            .await
            .unwrap();
        let content = result.output.as_ref().unwrap().get("content").and_then(Value::as_str).unwrap();
        assert!(content.contains("# Confirmed skill"), "{content}");
    }

    #[test]
    fn reads_mcp_manifest_and_addresses() {
        assert_eq!(mcp_content(&json!({"contents":[{"text":"body"}]})).as_deref(), Some("body"));
        let blob = base64::engine::general_purpose::STANDARD.encode("body");
        assert_eq!(mcp_content(&json!({"contents":[{"blob":blob}]})).as_deref(), Some("body"));
        assert_eq!(parse_address("docs:skill://acme/billing/refunds/SKILL.md"), Some(("docs", "skill://acme/billing/refunds/SKILL.md")));
        assert_eq!(parse_address("docs:deploy"), None);
        assert_eq!(address_id("docs", "skill://acme/billing/refunds/SKILL.md"), "docs:billing.refunds");
    }

    #[test]
    fn prepares_output() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("my-skill");
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("SKILL.md"), "x").unwrap();
        std::fs::write(root.join("scripts/run.sh"), "x").unwrap();
        std::fs::write(root.join(".hidden"), "x").unwrap();
        let skill = SkillInfo { id: "my-skill".into(), name: "My Skill".into(), description: None, path: root.join("SKILL.md"), content: "\n# Body\n".into(), files: vec![] };
        let (directory, output) = prepare(&skill);
        let d = root.to_string_lossy();
        assert_eq!(directory, d);
        // Absolute glob matches in the platform's form.
        let (hidden, script) = (root.join(".hidden"), root.join("scripts").join("run.sh"));
        let (hidden, script) = (hidden.display(), script.display());
        assert_eq!(
            output,
            format!(
                "<skill_content name=\"My Skill\">\n# Skill: My Skill\n\n# Body\n\nBase directory for this skill: {d}\nRelative paths in this skill (e.g., scripts/, reference/) are relative to this base directory.\nNote: file list is sampled.\n\n<skill_files>\n<file>{hidden}</file>\n<file>{script}</file>\n</skill_files>\n</skill_content>"
            )
        );
    }

    /// A skill directory is untrusted input: a symlinked dir must not
    /// pull files from outside the skill into the listing, and a
    /// symlink cycle back to the root must not hang the scan.
    #[cfg(unix)]
    #[test]
    fn scan_stays_inside_the_skill_and_survives_symlink_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("my-skill");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("SKILL.md"), "x").unwrap();
        std::fs::write(root.join("real.txt"), "x").unwrap();
        std::fs::write(outside.join("secret.txt"), "x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linked-dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("linked-file.txt")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();

        let started = std::time::Instant::now();
        let mut found = Vec::new();
        scan_files(&root, &mut found);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "scan took {:?}", started.elapsed());
        let names: Vec<String> = found.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert!(names.contains(&"real.txt".to_string()), "{names:?}");
        assert!(!names.contains(&"secret.txt".to_string()), "outside file leaked: {names:?}");
        assert!(!names.contains(&"linked-file.txt".to_string()), "symlinked file listed: {names:?}");
        assert!(found.len() <= 2, "cycle multiplied entries: {found:?}");
    }
}
