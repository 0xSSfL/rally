//! A token-budgeted repository map.
//!
//! The map is a pure function of a checkout: it walks the tree (respecting
//! `.gitignore`), extracts definitions and signatures per language, ranks files
//! by the reference graph, and cuts the rendered listing to a token budget.
//! Extraction is cached per file by content hash, so an unchanged tree is not
//! re-parsed.
//!
//! Supported languages: Rust (`syn`). Other languages are reported as
//! unsupported (no tree-sitter grammar is a dependency of this workspace) and
//! never fail the map.
//!
//! The crate is a library only: nothing in the runtime is wired to it.

pub mod cache;
pub mod extract;
pub mod language;
pub mod map;
pub mod rank;

pub use cache::CacheStats;
pub use extract::{ExtractError, Extracted, Symbol, SymbolKind};
pub use language::Language;
pub use map::{BuildOptions, FileStatus, LanguageReport, MapEntry, RepoMap, build};
