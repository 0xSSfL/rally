//! `glob` (`core/src/tool/plugin/glob.ts`).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use super::grep::{DEFAULT_SEARCH_LIMIT, DEFAULT_SEARCH_TIMEOUT_MS, timeout_error};
use crate::file_access::{self, Kind};
use crate::ripgrep::{GlobInput, Ripgrep};
use crate::tool::{DefinitionContext, ErrorCause, OutputBound, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode, meta};
use crate::util;

pub const DESCRIPTION: &str = "Search file paths using a glob pattern (examples: \"**/*.ts\", \"src/**/*.tsx\").";

/// `toModelContent(entries, truncated)`.
pub fn to_model_content(paths: &[String], truncated: bool) -> String {
    let mut lines: Vec<String> = if paths.is_empty() { vec!["No files found".into()] } else { paths.to_vec() };
    if truncated {
        lines.push(String::new());
        lines.push(format!(
            "(Results are truncated: showing first {} results. Consider using a more specific path or pattern.)",
            paths.len()
        ));
    }
    lines.join("\n")
}

#[derive(Deserialize)]
struct Input {
    pattern: String,
    path: Option<String>,
    hidden: Option<bool>,
    limit: Option<usize>,
}

pub struct GlobTool {
    ripgrep: Arc<Ripgrep>,
}

impl GlobTool {
    pub fn new(ripgrep: Arc<Ripgrep>) -> Self {
        Self { ripgrep }
    }
}

#[async_trait]
impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn options(&self) -> ToolOptions {
        ToolOptions::direct()
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability { crate::host::TeamToolCapability::ReadOnly }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        super::definition("glob", DESCRIPTION, include_str!("../../schemas/glob.json"))
    }

    /// `path` is a `RelativePath` (a branded string with that identifier), so a non-string reads
    /// `Expected RelativePath`.
    fn validate(&self, input: &Value) -> Vec<crate::validate::Issue> {
        let definition = self.definition(&DefinitionContext::default());
        let path = [crate::validate::PathSegment::Key("path".into())];
        crate::validate::validate(&definition.input_schema, input, crate::validate::Flavor::Effect)
            .into_iter()
            .map(|mut issue| {
                if issue.path == path && issue.message == "Expected string" {
                    issue.message = "Expected RelativePath".into();
                }
                issue
            })
            .collect()
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: Input = decode(input)?;
        let leaf = format!("Unable to find files matching {}", input.pattern);
        let search_path = input.path.clone().filter(|p| p != "undefined" && p != "null");
        let shown = search_path.clone().unwrap_or_else(|| ".".into());
        let target = file_access::resolve(&ctx, &shown, Some(Kind::Directory));
        file_access::authorize_external(&ctx, &[&target], None).await.map_err(super::perm(leaf.clone()))?;
        let mut metadata = meta(vec![("root", json!(shown))]);
        if let Some(p) = &search_path {
            metadata.insert("path".into(), json!(p));
        }
        if let Some(h) = input.hidden {
            metadata.insert("hidden".into(), json!(h));
        }
        if let Some(l) = input.limit {
            metadata.insert("limit".into(), json!(l));
        }
        super::assert(&ctx, "glob", vec![input.pattern.clone()], Some(vec!["*".into()]), Some(metadata))
            .await
            .map_err(super::perm(leaf.clone()))?;
        match std::fs::metadata(&target.absolute) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(ToolError::new(format!("Search path is not a directory: {shown}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ToolError::new(format!("Search path does not exist: {shown}")));
            }
            Err(e) => return Err(ToolError::with_cause(leaf, ErrorCause::Error(e.to_string()))),
        }
        let root = target.absolute.clone();
        let limit = input.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
        let search = self.ripgrep.glob(GlobInput { cwd: &root, pattern: &input.pattern, limit: limit + 1, hidden: input.hidden == Some(true), follow: false });
        let entries = match tokio::time::timeout(Duration::from_millis(DEFAULT_SEARCH_TIMEOUT_MS), search).await {
            Err(_) => return Err(timeout_error()),
            Ok(Err(crate::ripgrep::RipgrepError::InvalidGlob(message))) => return Err(ToolError::new(format!("Invalid glob in pattern {message}"))),
            Ok(Err(error)) => return Err(ToolError::with_cause(leaf, ErrorCause::Error(error.to_string()))),
            Ok(Ok(entries)) => entries,
        };
        let truncated = entries.len() > limit;
        let relative: Vec<String> =
            entries.iter().take(limit).map(|e| util::relative(&ctx.directory, &util::resolve(&root, e))).collect();
        let absolute: Vec<String> = relative.iter().map(|r| util::resolve(&ctx.directory, r).to_string_lossy().into_owned()).collect();
        let full = to_model_content(&absolute, truncated);
        let bound = crate::tool_output::bound_text(&full, crate::tool_output::search_max_bytes(&ctx.config), &ctx.global.data);
        let mut metadata = meta(vec![("count", json!(relative.len()))]);
        if crate::tool_output::search_cap_disabled(&ctx.config) {
            // The documented rollback keeps the legacy contract: the key is
            // always present, so the generic bound still skips this result.
            metadata.insert("truncated".into(), json!(truncated));
        } else if truncated || bound.bounded {
            // Set only when the tool actually bounded something: the result
            // count or the byte budget.
            metadata.insert("truncated".into(), json!(true));
        }
        if let Some(path) = &bound.output_path {
            metadata.insert("outputPath".into(), json!(path.to_string_lossy()));
        }
        let mut result = ToolResult::text(bound.text)
            .with_output(Value::Array(relative.iter().map(|p| json!({"path": p, "type": "file"})).collect()))
            .with_metadata(metadata);
        if bound.bounded {
            result = result.with_bound(OutputBound::bounded("glob_max_bytes", bound.output_path.clone()));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(to_model_content(&[], false), "No files found");
        assert_eq!(
            to_model_content(&["/a".into(), "/b".into()], true),
            "/a\n/b\n\n(Results are truncated: showing first 2 results. Consider using a more specific path or pattern.)"
        );
    }

    #[test]
    fn non_string_path_expects_relative_path() {
        let tool = GlobTool::new(Arc::new(crate::ripgrep::Ripgrep::new(std::env::temp_dir(), reqwest::Client::new())));
        let messages = |input: Value| tool.validate(&input).into_iter().map(|i| (i.path_text(), i.message)).collect::<Vec<_>>();
        assert_eq!(
            messages(json!({"pattern": "*", "path": null, "hidden": "x"})),
            [("path".to_string(), "Expected RelativePath".to_string()), ("hidden".to_string(), "Expected boolean".to_string())]
        );
        assert_eq!(messages(json!({"pattern": 5, "path": "."})), [("pattern".to_string(), "Expected string".to_string())]);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_large_listing_is_bounded_and_the_full_result_is_saved() {
        use crate::tool::ToolConfig;
        let Some(rg) = crate::util::which("rg", None) else { return };
        let dir = tempfile::tempdir().unwrap();
        for i in 0..80 {
            std::fs::write(dir.path().join(format!("{i:03}-{}", "g".repeat(90))), "x").unwrap();
        }
        let mut ripgrep = Ripgrep::new(dir.path().join("bin"), reqwest::Client::new());
        ripgrep.override_path = Some(rg);
        let tool = GlobTool::new(Arc::new(ripgrep));
        let ctx = crate::tool_output::test_support::context(dir.path(), ToolConfig { tool_output_grep_max_bytes: Some(400), ..Default::default() });
        let result = tool.execute(json!({"pattern": "*"}), ctx).await.unwrap();
        let text = result.text_content();
        assert!(text.len() <= 400, "{}", text.len());
        let metadata = result.metadata.as_ref().unwrap();
        assert_eq!(metadata["truncated"], json!(true));
        let saved = std::fs::read_to_string(metadata["outputPath"].as_str().unwrap()).unwrap();
        assert_eq!(saved.lines().count(), 80, "every path is in the saved file");
        let last = saved.lines().last().unwrap();
        assert!(!text.contains(last), "a path beyond the boundary is still saved");
        eprintln!("HO-05 glob: inline={} saved={} paths_saved={}", text.len(), saved.len(), saved.lines().count());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_small_listing_sets_no_truncated_key() {
        use crate::tool::ToolConfig;
        let Some(rg) = crate::util::which("rg", None) else { return };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "x").unwrap();
        let mut ripgrep = Ripgrep::new(dir.path().join("bin"), reqwest::Client::new());
        ripgrep.override_path = Some(rg);
        let tool = GlobTool::new(Arc::new(ripgrep));
        let ctx = crate::tool_output::test_support::context(dir.path(), ToolConfig::default());
        let result = tool.execute(json!({"pattern": "*"}), ctx).await.unwrap();
        let metadata = result.metadata.as_ref().unwrap();
        assert!(metadata.get("truncated").is_none(), "only an actual bound sets it: {metadata:?}");
        assert!(metadata.get("outputPath").is_none());
    }
}
