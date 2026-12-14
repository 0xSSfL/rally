//! Building the map: walk, extract (cached), rank, render, cut to budget.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use sha2::{Digest, Sha256};

use crate::cache::{CacheStats, MapCache};
use crate::extract::{self, ExtractError, Extracted, Symbol};
use crate::language::Language;
use crate::rank;

/// Default token budget for the rendered map.
pub const DEFAULT_TOKEN_BUDGET: usize = 1_024;
/// Default cap on one file's size.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Default cap on the number of source files.
pub const DEFAULT_MAX_FILES: usize = 10_000;

/// What a build is allowed to spend and see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildOptions {
    /// The rendered map is cut to this many estimated tokens.
    pub token_budget: usize,
    /// Files larger than this are recorded and skipped.
    pub max_file_bytes: u64,
    /// At most this many source files are considered (sorted path order).
    pub max_files: usize,
    /// Where the incremental extraction cache lives; `None` disables it.
    pub cache_dir: Option<PathBuf>,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            token_budget: DEFAULT_TOKEN_BUDGET,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
            max_files: DEFAULT_MAX_FILES,
            cache_dir: None,
        }
    }
}

/// Approximate tokens of `text`: four characters per token, rounded up. There
/// is no tokenizer dependency, so this is an estimate, not a provider count.
pub fn estimate_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

/// What happened to one source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileStatus {
    Parsed {
        path: PathBuf,
        symbols: usize,
        references: usize,
        cached: bool,
    },
    /// The language has no extractor in this build.
    Unsupported { path: PathBuf, language: Language },
    /// Over the size cap.
    TooLarge { path: PathBuf, bytes: u64 },
    /// Supported language, but the file did not parse.
    ParseError { path: PathBuf, message: String },
}

impl FileStatus {
    pub fn path(&self) -> &Path {
        match self {
            FileStatus::Parsed { path, .. }
            | FileStatus::Unsupported { path, .. }
            | FileStatus::TooLarge { path, .. }
            | FileStatus::ParseError { path, .. } => path,
        }
    }
}

/// Per-language totals: what was parsed, what has no extractor, what failed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LanguageReport {
    pub supported: bool,
    pub parsed: usize,
    pub unsupported: usize,
    pub failed: usize,
}

/// One file's contribution to the rendered map.
#[derive(Debug, Clone, PartialEq)]
pub struct MapEntry {
    pub path: PathBuf,
    pub rank: f64,
    pub symbols: Vec<Symbol>,
}

/// The built map.
#[derive(Debug, Clone)]
pub struct RepoMap {
    /// The rendered, budget-cut map.
    pub text: String,
    /// Estimated tokens of `text` ([`estimate_tokens`]).
    pub tokens: usize,
    pub budget: usize,
    /// The files that made it into the map, in rank order.
    pub entries: Vec<MapEntry>,
    /// Every source file considered, in path order.
    pub files: Vec<FileStatus>,
    pub languages: BTreeMap<Language, LanguageReport>,
    pub cache: CacheStats,
    /// Source files left out by `max_files`.
    pub skipped_by_file_cap: usize,
}

/// Build a map of the checkout at `root`.
pub fn build(root: &Path, options: &BuildOptions) -> anyhow::Result<RepoMap> {
    anyhow::ensure!(root.is_dir(), "{} is not a directory", root.display());
    let mut paths = walk(root)?;
    paths.sort();
    let total = paths.len();
    paths.truncate(options.max_files);
    let skipped_by_file_cap = total - paths.len();

    let mut cache = options
        .cache_dir
        .as_deref()
        .map(MapCache::load)
        .unwrap_or_default();
    let mut stats = CacheStats {
        entries_loaded: cache.len(),
        ..Default::default()
    };
    let mut files = Vec::new();
    let mut languages: BTreeMap<Language, LanguageReport> = BTreeMap::new();
    let mut keys = BTreeSet::new();
    // Parallel to `parsed_paths`: the extraction of each parsed file.
    let mut parsed_paths: Vec<PathBuf> = Vec::new();
    let mut parsed: Vec<Extracted> = Vec::new();

    for path in &paths {
        let relative = path.strip_prefix(root).unwrap_or(path).to_path_buf();
        let key = relative.to_string_lossy().replace('\\', "/");
        keys.insert(key.clone());
        let language = Language::from_path(path).unwrap_or(Language::Other);
        let report = languages.entry(language).or_insert(LanguageReport {
            supported: extract::supported(language),
            ..Default::default()
        });
        if !extract::supported(language) {
            report.unsupported += 1;
            files.push(FileStatus::Unsupported {
                path: relative,
                language,
            });
            continue;
        }
        let metadata = std::fs::metadata(path)?;
        if metadata.len() > options.max_file_bytes {
            files.push(FileStatus::TooLarge {
                path: relative,
                bytes: metadata.len(),
            });
            continue;
        }
        let bytes = std::fs::read(path)?;
        let sha256 = hex::encode(Sha256::digest(&bytes));
        if let Some(hit) = cache.get(&key, &sha256) {
            stats.hits += 1;
            report.parsed += 1;
            files.push(FileStatus::Parsed {
                path: relative,
                symbols: hit.symbols.len(),
                references: hit.references.len(),
                cached: true,
            });
            parsed_paths.push(PathBuf::from(key));
            parsed.push(hit.clone());
            continue;
        }
        stats.misses += 1;
        let source = match std::str::from_utf8(&bytes) {
            Ok(source) => source,
            Err(error) => {
                report.failed += 1;
                files.push(FileStatus::ParseError {
                    path: relative,
                    message: format!("not UTF-8: {error}"),
                });
                continue;
            }
        };
        match extract::extract(language, source) {
            Ok(out) => {
                cache.insert(key.clone(), sha256, out.clone());
                report.parsed += 1;
                files.push(FileStatus::Parsed {
                    path: relative,
                    symbols: out.symbols.len(),
                    references: out.references.len(),
                    cached: false,
                });
                parsed_paths.push(PathBuf::from(key));
                parsed.push(out);
            }
            Err(ExtractError::Unsupported { language }) => {
                report.unsupported += 1;
                files.push(FileStatus::Unsupported {
                    path: relative,
                    language,
                });
            }
            Err(ExtractError::Parse(message)) => {
                report.failed += 1;
                files.push(FileStatus::ParseError {
                    path: relative,
                    message,
                });
            }
        }
    }

    if let Some(dir) = &options.cache_dir {
        cache.retain(&keys);
        // A cache write failure only costs a future re-parse; it never fails the map.
        let _ = cache.save(dir);
        stats.entries_written = cache.len();
    }

    // Reference graph: an edge for each reference that resolves to a definition
    // in another file, weighted down when many files share the name.
    let mut definitions: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, out) in parsed.iter().enumerate() {
        for name in &out.definitions {
            definitions.entry(name.as_str()).or_default().push(index);
        }
    }
    let mut edges = rank::Edges::new();
    for (index, out) in parsed.iter().enumerate() {
        for reference in &out.references {
            let Some(targets) = definitions.get(reference.as_str()) else {
                continue;
            };
            let weight = 1.0 / targets.len() as f64;
            for &target in targets {
                if target != index {
                    *edges.entry((index, target)).or_insert(0.0) += weight;
                }
            }
        }
    }
    let ranks = rank::rank(parsed.len(), &edges);

    // Rank order: score first, path second, so equal scores are still stable.
    let mut order: Vec<usize> = (0..parsed.len()).collect();
    order.sort_by(|&a, &b| {
        ranks[b]
            .total_cmp(&ranks[a])
            .then_with(|| parsed_paths[a].cmp(&parsed_paths[b]))
    });

    let budget = options.token_budget;
    let mut text = String::new();
    let mut entries = Vec::new();
    for index in order {
        if parsed[index].symbols.is_empty() {
            continue;
        }
        let header_start = text.len();
        text.push_str(&parsed_paths[index].to_string_lossy());
        text.push_str(":\n");
        let mut entry = MapEntry {
            path: parsed_paths[index].clone(),
            rank: ranks[index],
            symbols: Vec::new(),
        };
        for symbol in &parsed[index].symbols {
            let line = format!("  {}\n", symbol.signature);
            text.push_str(&line);
            if estimate_tokens(&text) > budget {
                text.truncate(text.len() - line.len());
                break;
            }
            entry.symbols.push(symbol.clone());
        }
        if entry.symbols.is_empty() {
            text.truncate(header_start);
            // Rank order: if even one symbol of the best remaining file does not
            // fit, no lower-ranked file will.
            break;
        }
        entries.push(entry);
    }

    Ok(RepoMap {
        tokens: estimate_tokens(&text),
        text,
        budget,
        entries,
        files,
        languages,
        cache: stats,
        skipped_by_file_cap,
    })
}

/// Source files under `root`, respecting ignore files and skipping hidden paths.
fn walk(root: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(true)
        .ignore(true)
        .git_ignore(true)
        .git_global(false)
        .git_exclude(true)
        .parents(false)
        .require_git(false)
        .follow_links(false);
    let mut paths = Vec::new();
    for entry in builder.build() {
        let entry = entry?;
        if entry.file_type().is_some_and(|kind| kind.is_file())
            && Language::from_path(entry.path()).is_some()
        {
            paths.push(entry.into_path());
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, content: &str) {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }

    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "src/lib.rs",
            "mod alpha;\npub use crate::alpha::Alpha;\n",
        );
        write(
            dir.path(),
            "src/alpha.rs",
            "pub struct Alpha;\npub fn make() -> Alpha { Alpha }\n",
        );
        write(
            dir.path(),
            "src/beta.rs",
            "use crate::alpha::Alpha;\npub fn use_it(a: Alpha) {}\n",
        );
        dir
    }

    fn options() -> BuildOptions {
        BuildOptions {
            token_budget: 64,
            ..Default::default()
        }
    }

    #[test]
    fn the_same_tree_builds_the_same_map() {
        let dir = tree();
        let first = build(dir.path(), &options()).unwrap();
        let second = build(dir.path(), &options()).unwrap();
        assert_eq!(first.text, second.text);
        assert_eq!(first.entries, second.entries);
        assert_eq!(first.files, second.files);
    }

    #[test]
    fn the_budget_is_respected() {
        let dir = tree();
        for budget in [0, 1, 4, 8, 64] {
            let map = build(
                dir.path(),
                &BuildOptions {
                    token_budget: budget,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(
                map.tokens <= budget,
                "budget {budget}: {} tokens",
                map.tokens
            );
            assert!(estimate_tokens(&map.text) <= budget);
        }
        let map = build(
            dir.path(),
            &BuildOptions {
                token_budget: 1_000,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            map.tokens > 8,
            "a large budget is actually used: {}",
            map.tokens
        );
    }

    #[test]
    fn a_large_synthetic_tree_ranks_the_referenced_file_first() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "src/lib.rs", "mod hub;\nmod leaf;\n");
        write(
            dir.path(),
            "src/hub.rs",
            "pub struct Hub;\npub fn hub() -> Hub { Hub }\n",
        );
        write(dir.path(), "src/leaf.rs", "pub fn leaf() {}\n");
        for i in 0..48 {
            write(
                dir.path(),
                &format!("src/worker_{i:02}.rs"),
                &format!("use crate::hub::Hub;\npub fn work_{i}(h: Hub) -> Hub {{ h }}\n"),
            );
        }
        let map = build(
            dir.path(),
            &BuildOptions {
                token_budget: 512,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(map.files.len(), 51);
        assert_eq!(map.languages[&Language::Rust].parsed, 51);
        assert!(map.tokens <= 512);
        assert_eq!(
            map.entries[0].path,
            PathBuf::from("src/hub.rs"),
            "{:?}",
            map.entries
                .iter()
                .map(|e| (&e.path, e.rank))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_multilanguage_tree_reports_unsupported_languages_without_failing() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "a.rs", "pub fn a() {}\n");
        write(dir.path(), "b.py", "def b(): pass\n");
        write(dir.path(), "c.ts", "export function c() {}\n");
        write(dir.path(), "notes.md", "# not code\n");
        let map = build(dir.path(), &options()).unwrap();
        assert_eq!(
            map.files.len(),
            3,
            "markdown is not a source file: {:?}",
            map.files
        );
        assert_eq!(map.languages[&Language::Rust].parsed, 1);
        assert_eq!(map.languages[&Language::Python].unsupported, 1);
        assert_eq!(map.languages[&Language::TypeScript].unsupported, 1);
        assert!(map.files.contains(&FileStatus::Unsupported {
            path: "b.py".into(),
            language: Language::Python
        }));
        assert!(map.files.contains(&FileStatus::Unsupported {
            path: "c.ts".into(),
            language: Language::TypeScript
        }));
    }

    #[test]
    fn a_parse_error_is_recorded_and_the_tree_continues() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "bad.rs", "fn broken( {\n");
        write(dir.path(), "good.rs", "pub fn good() {}\n");
        let map = build(dir.path(), &options()).unwrap();
        assert!(
            matches!(map.files[0], FileStatus::ParseError { .. }),
            "{:?}",
            map.files[0]
        );
        assert_eq!(
            map.files[1],
            FileStatus::Parsed {
                path: "good.rs".into(),
                symbols: 1,
                references: 0,
                cached: false
            }
        );
        assert!(map.text.contains("good.rs"));
    }

    #[test]
    fn gitignored_files_are_not_walked() {
        let dir = tree();
        write(dir.path(), ".gitignore", "generated/\n");
        write(dir.path(), "generated/huge.rs", "pub fn hidden() {}\n");
        let map = build(dir.path(), &options()).unwrap();
        assert!(
            !map.files.iter().any(|f| f.path().starts_with("generated")),
            "{:?}",
            map.files
        );
    }

    #[test]
    fn a_size_cap_skips_a_file_by_name() {
        let dir = tree();
        write(dir.path(), "src/big.rs", &"pub fn x() {}\n".repeat(100));
        let map = build(
            dir.path(),
            &BuildOptions {
                max_file_bytes: 64,
                ..options()
            },
        )
        .unwrap();
        assert!(map.files.iter().any(|f| matches!(f, FileStatus::TooLarge { path, .. } if path == Path::new("src/big.rs"))), "{:?}", map.files);
        assert!(!map.text.contains("big.rs"));
    }

    #[test]
    fn the_cache_reuses_unchanged_files_and_reparses_one_changed_file() {
        let dir = tree();
        let cache = tempfile::tempdir().unwrap();
        let options = BuildOptions {
            cache_dir: Some(cache.path().to_path_buf()),
            ..options()
        };
        let first = build(dir.path(), &options).unwrap();
        assert_eq!(first.cache.hits, 0);
        assert_eq!(first.cache.misses, 3);

        let second = build(dir.path(), &options).unwrap();
        assert_eq!((second.cache.hits, second.cache.misses), (3, 0));
        assert_eq!(second.text, first.text, "the cache does not change the map");

        write(
            dir.path(),
            "src/beta.rs",
            "use crate::alpha::Alpha;\npub fn use_it(a: Alpha) {}\npub fn added() {}\n",
        );
        let third = build(dir.path(), &options).unwrap();
        assert_eq!((third.cache.hits, third.cache.misses), (2, 1));
        let beta = third
            .files
            .iter()
            .find(|f| f.path() == Path::new("src/beta.rs"))
            .unwrap();
        assert!(
            matches!(beta, FileStatus::Parsed { cached: false, .. }),
            "{beta:?}"
        );
        let alpha = third
            .files
            .iter()
            .find(|f| f.path() == Path::new("src/alpha.rs"))
            .unwrap();
        assert!(
            matches!(alpha, FileStatus::Parsed { cached: true, .. }),
            "{alpha:?}"
        );
    }
}
