//! `repomap` (Division 4 harvest): a budgeted symbol map of a tree, so a model can
//! orient in an unfamiliar codebase in one cheap call instead of many grep/read rounds.
//!
//! Idea harvested from Aider's repo map (and AiderDesk's tree-sitter variant): extract
//! definitions, rank them by how often the rest of the tree references them, boost symbols
//! the caller mentions, and render only what fits a character budget. This is a clean-room
//! reimplementation: no competitor code, prompts, or assets. Rally deliberately removed
//! tree-sitter , so extraction is line-pattern based over the
//! common definition forms; it is an orientation aid, not a parser, and says so to the model.
//!
//! Registered by default (see `tools::builtin`); opt out with `RALLY_REPOMAP=0`
//! (or `false`/`no`/`off`), which also drops its tool schema from every prompt. Read-only;
//! permission action is `grep`, so read-only agents (explore/reviewer) that allow grep can
//! use it and agents that deny grep cannot.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::file_access;
use crate::tool::{DefinitionContext, Tool, ToolContext, ToolDefinition, ToolError, ToolOptions, ToolResult, decode};

pub const DESCRIPTION: &str = "Return a compact, ranked map of the definitions (functions, types, classes) in a directory tree: file paths with their most-referenced symbols and line numbers, fitted to a character budget. Use it once to orient in an unfamiliar codebase before targeted grep/read calls, instead of reading whole files. It is a heuristic line-pattern scan, not a parser: signatures may be truncated and some definitions missed, so verify with read before editing. Pass `query` with words from the task to boost relevant files/symbols. Respects .gitignore; skips binaries, lockfiles, and files over 256 KiB.";

pub const DEFAULT_MAX_CHARS: usize = 6_000;
const MAX_FILES: usize = 4_000;
const MAX_FILE_BYTES: u64 = 256 * 1024;

/// Default-on env switch: only an explicit `0`/`false`/`no`/`off` opts out.
pub fn enabled_from(value: Option<&str>) -> bool {
    !matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "false" | "no" | "off"))
}

pub fn enabled() -> bool {
    enabled_from(std::env::var("RALLY_REPOMAP").ok().as_deref())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub kind: &'static str,
    pub name: String,
    pub line: usize,
    pub signature: String,
    pub exported: bool,
}

fn ident_after<'a>(line: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(keyword)?;
    let rest = rest.strip_prefix(|c: char| c.is_whitespace())?;
    let rest = rest.trim_start();
    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// Definition forms per extension. Deliberately conservative: a missed symbol costs a grep,
/// a bogus symbol costs trust in the map.
pub fn extract_symbols(ext: &str, text: &str) -> Vec<Symbol> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with('#') && ext != "py" {
            continue;
        }
        let exported = line.starts_with("pub ") || line.starts_with("pub(") || line.starts_with("export ");
        let body = line
            .strip_prefix("pub(crate) ")
            .or_else(|| line.strip_prefix("pub "))
            .or_else(|| line.strip_prefix("export default "))
            .or_else(|| line.strip_prefix("export "))
            .unwrap_or(line);
        let found: Option<(&'static str, &str)> = match ext {
            "rs" => ["async fn", "fn", "struct", "enum", "trait", "type", "const", "static", "mod"]
                .iter()
                .find_map(|k| ident_after(body, k).map(|n| (if k.ends_with("fn") { "fn" } else { *k }, n)))
                .or_else(|| body.strip_prefix("impl ").map(|r| ("impl", r.split_whitespace().next().unwrap_or("")))),
            "py" => ["async def", "def", "class"]
                .iter()
                .find_map(|k| ident_after(body, k).map(|n| (if k.ends_with("def") { "def" } else { "class" }, n))),
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => ["function", "class", "interface", "enum", "type"]
                .iter()
                .find_map(|k| ident_after(body, k).map(|n| (*k, n)))
                .or_else(|| {
                    // const name = (...) => / const name = function
                    let rest = body.strip_prefix("const ").or_else(|| body.strip_prefix("let "))?.trim_start();
                    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
                    let name = &rest[..end];
                    (!name.is_empty() && (rest.contains("=>") || rest.contains("= function") || rest.contains("= async"))).then_some(("fn", name))
                }),
            "go" => ident_after(body, "func")
                .map(|n| ("func", n))
                .or_else(|| {
                    let rest = body.strip_prefix("func (")?.split(')').nth(1)?.trim_start();
                    let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
                    (end > 0).then_some(("func", &rest[..end]))
                })
                .or_else(|| ident_after(body, "type").map(|n| ("type", n))),
            "rb" => ["def", "class", "module"].iter().find_map(|k| ident_after(body, k).map(|n| (*k, n))),
            "php" => ["function", "class", "interface", "trait"].iter().find_map(|k| ident_after(body, k).map(|n| (*k, n))),
            "java" | "cs" | "kt" | "scala" => {
                let b = body.strip_prefix("public ").or_else(|| body.strip_prefix("private ")).or_else(|| body.strip_prefix("protected ")).unwrap_or(body);
                ["class", "interface", "enum", "record", "fun"].iter().find_map(|k| ident_after(b, k).map(|n| (*k, n)))
            }
            "c" | "h" | "cpp" | "hpp" | "cc" => ["struct", "class", "enum"].iter().find_map(|k| ident_after(body, k).map(|n| (*k, n))),
            "sh" | "bash" | "zsh" => ident_after(body, "function").map(|n| ("fn", n)),
            _ => None,
        };
        if let Some((kind, name)) = found {
            if !name.is_empty() && name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') {
                let signature: String = line.chars().take(120).collect();
                out.push(Symbol { kind, name: name.to_string(), line: i + 1, signature, exported });
            }
        }
    }
    out
}

const SOURCE_EXTS: &[&str] = &[
    "rs", "py", "ts", "tsx", "js", "jsx", "mjs", "cjs", "go", "rb", "php", "java", "cs", "kt", "scala", "c", "h", "cpp", "hpp", "cc", "sh", "bash", "zsh",
];

#[derive(Debug, Default)]
pub struct MapOutput {
    pub text: String,
    pub files_scanned: usize,
    pub symbols_found: usize,
    pub truncated: bool,
}

/// Build the map for `root`. `query` words boost matching paths/symbol names (Aider's
/// mentioned-file/identifier prioritisation, reduced to one string).
pub fn build_map(root: &Path, query: Option<&str>, max_chars: usize) -> MapOutput {
    let max_chars = max_chars.clamp(500, 20_000);
    let query_words: Vec<String> = query
        .unwrap_or("")
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|w| w.len() >= 3)
        .map(|w| w.to_lowercase())
        .collect();

    let mut files: Vec<(PathBuf, String, Vec<Symbol>)> = Vec::new();
    let mut word_counts: HashMap<String, usize> = HashMap::new();
    let walker = ignore::WalkBuilder::new(root).hidden(true).git_ignore(true).git_global(false).git_exclude(true).follow_links(false).build();
    for entry in walker.flatten() {
        if files.len() >= MAX_FILES {
            break;
        }
        let path = entry.path();
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !SOURCE_EXTS.contains(&ext) || entry.metadata().map(|m| m.len() > MAX_FILE_BYTES).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        if text.contains('\0') {
            continue;
        }
        for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
            if word.len() >= 2 {
                *word_counts.entry(word.to_string()).or_default() += 1;
            }
        }
        let symbols = extract_symbols(ext, &text);
        if !symbols.is_empty() {
            files.push((path.to_path_buf(), ext.to_string(), symbols));
        }
    }

    let symbols_found: usize = files.iter().map(|f| f.2.len()).sum();
    let files_scanned = files.len();

    // Score: references elsewhere in the tree (word count minus the definition itself),
    // exported bonus, query-mention bonus. Deterministic tie-breaks throughout.
    let mut scored: Vec<(i64, String, Vec<(i64, Symbol)>)> = files
        .into_iter()
        .map(|(path, _ext, symbols)| {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let path_boost = if query_words.iter().any(|w| rel.to_lowercase().contains(w)) { 25 } else { 0 };
            let mut syms: Vec<(i64, Symbol)> = symbols
                .into_iter()
                .map(|s| {
                    let refs = word_counts.get(&s.name).copied().unwrap_or(1).saturating_sub(1) as i64;
                    let mention = if query_words.iter().any(|w| s.name.to_lowercase().contains(w)) { 25 } else { 0 };
                    (refs.min(50) + mention + if s.exported { 3 } else { 0 }, s)
                })
                .collect();
            syms.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.line.cmp(&b.1.line)));
            let file_score = path_boost + syms.iter().take(5).map(|s| s.0).sum::<i64>();
            (file_score, rel, syms)
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));

    let mut text = format!("# repo map: {files_scanned} files with definitions, {symbols_found} symbols (heuristic scan; verify with read)\n");
    let mut truncated = false;
    'outer: for (_score, rel, syms) in &scored {
        let header = format!("\n{rel}:\n");
        if text.len() + header.len() > max_chars {
            truncated = true;
            break;
        }
        text.push_str(&header);
        for (_s, sym) in syms {
            let line = format!("  {} {} (line {})\n", sym.kind, sym.name, sym.line);
            if text.len() + line.len() > max_chars {
                truncated = true;
                break 'outer;
            }
            text.push_str(&line);
        }
    }
    if truncated {
        text.push_str("<repo map truncated to budget; pass query or a narrower path>\n");
    }
    MapOutput { text, files_scanned, symbols_found, truncated }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Input {
    path: Option<String>,
    query: Option<String>,
    max_chars: Option<usize>,
}

pub struct RepoMapTool;

#[async_trait]
impl Tool for RepoMapTool {
    fn name(&self) -> &str {
        "repomap"
    }

    fn options(&self) -> ToolOptions {
        // Read-only discovery: inherit grep's permission identity so explore/reviewer
        // (deny *, allow grep/read/glob) can use it without a new permission category.
        ToolOptions { permission: Some("grep".into()), ..ToolOptions::direct() }
    }

    fn team_capability(&self) -> crate::host::TeamToolCapability {
        crate::host::TeamToolCapability::ReadOnly
    }

    fn definition(&self, _ctx: &DefinitionContext) -> ToolDefinition {
        ToolDefinition::new(
            "repomap",
            DESCRIPTION,
            json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Directory to map, relative to the session directory. Defaults to the session directory."},
                    "query": {"type": "string", "description": "Words from the task; matching files/symbols are ranked first."},
                    "maxChars": {"type": "integer", "minimum": 500, "maximum": 20000, "description": "Character budget for the map (default 6000, roughly 1500 tokens)."}
                },
                "additionalProperties": false
            }),
        )
    }

    async fn execute(&self, input: Value, ctx: ToolContext) -> Result<ToolResult, ToolError> {
        let input: Input = decode(input)?;
        let target = file_access::resolve(&ctx, input.path.as_deref().unwrap_or("."), None);
        file_access::authorize_external(&ctx, &[&target], None).await.map_err(super::perm("Unable to map repository"))?;
        super::assert(&ctx, "grep", vec![target.resource.clone()], Some(vec!["*".into()]), None)
            .await
            .map_err(super::perm("Unable to map repository"))?;
        if !target.absolute.is_dir() {
            return Err(ToolError::new(format!("repomap path is not a directory: {}", input.path.as_deref().unwrap_or("."))));
        }
        let root = target.absolute.clone();
        let query = input.query.clone();
        let max_chars = input.max_chars.unwrap_or(DEFAULT_MAX_CHARS);
        let out = tokio::task::spawn_blocking(move || build_map(&root, query.as_deref(), max_chars))
            .await
            .map_err(|e| ToolError::new(format!("repomap failed: {e}")))?;
        Ok(ToolResult::text(out.text).with_output(json!({
            "filesScanned": out.files_scanned,
            "symbolsFound": out.symbols_found,
            "truncated": out.truncated,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_rust_python_typescript_go() {
        let rs = extract_symbols("rs", "pub fn alpha() {}\nstruct Beta;\nimpl Beta {}\n// fn ghost() {}\n");
        assert_eq!(rs.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["alpha", "Beta", "Beta"]);
        assert!(rs[0].exported);
        let py = extract_symbols("py", "def run():\n    pass\nclass Thing:\n    pass\n");
        assert_eq!(py.len(), 2);
        let ts = extract_symbols("ts", "export function go() {}\nexport const helper = (x) => x;\ninterface Shape {}\n");
        assert_eq!(ts.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["go", "helper", "Shape"]);
        let go = extract_symbols("go", "func Main() {}\nfunc (s *Server) Start() {}\ntype Config struct{}\n");
        assert_eq!(go.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Main", "Start", "Config"]);
    }

    #[test]
    fn ranks_referenced_and_mentioned_first_and_respects_budget() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "pub fn popular() {}\npopular(); popular(); popular();\n").unwrap();
        std::fs::write(dir.path().join("b.rs"), "pub fn obscure() {}\n").unwrap();
        std::fs::write(dir.path().join("c.rs"), "pub fn needle() {}\n").unwrap();
        let out = build_map(dir.path(), None, 6_000);
        assert!(out.text.find("popular").unwrap() < out.text.find("obscure").unwrap(), "{}", out.text);
        let boosted = build_map(dir.path(), Some("fix the needle bug"), 6_000);
        assert!(boosted.text.find("needle").unwrap() < boosted.text.find("popular").unwrap(), "{}", boosted.text);
        let small = build_map(dir.path(), None, 500);
        assert!(small.text.len() <= 500 + 80, "budget + truncation notice: {}", small.text.len());
    }

    #[test]
    fn skips_gitignored_and_binary_and_non_source() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".gitignore"), "ignored.rs\n").unwrap();
        std::fs::write(dir.path().join("ignored.rs"), "pub fn hidden() {}\n").unwrap();
        std::fs::write(dir.path().join("kept.rs"), "pub fn kept() {}\n").unwrap();
        std::fs::write(dir.path().join("notes.md"), "pub fn not_code() {}\n").unwrap();
        let out = build_map(dir.path(), None, 6_000);
        assert!(out.text.contains("kept"), "{}", out.text);
        assert!(!out.text.contains("hidden"), "{}", out.text);
        assert!(!out.text.contains("not_code"), "{}", out.text);
    }

    /// Micro-benchmark (ignored by default): `cargo test -p rally-tools repomap_bench -- --ignored --nocapture`
    /// Maps this crate's own source tree and reports wall time + output size vs raw source size.
    #[test]
    #[ignore]
    fn repomap_bench() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let start = std::time::Instant::now();
        let out = build_map(&root, Some("edit patch permission"), DEFAULT_MAX_CHARS);
        let elapsed = start.elapsed();
        println!(
            "repomap bench: {} files, {} symbols, {} chars out, {:?}",
            out.files_scanned,
            out.symbols_found,
            out.text.len(),
            elapsed
        );
        assert!(out.files_scanned > 20 && out.symbols_found > 100);
        assert!(elapsed.as_secs() < 10, "map must stay a cheap orientation call: {elapsed:?}");
    }

    #[test]
    fn repomap_defaults_on_with_explicit_opt_out() {
        assert!(enabled_from(None));
        assert!(enabled_from(Some("1")));
        for off in ["0", "false", "FALSE", "no", "off", " off "] {
            assert!(!enabled_from(Some(off)), "{off}");
        }
    }
}
