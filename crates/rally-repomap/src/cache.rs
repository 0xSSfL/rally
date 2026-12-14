//! Incremental extraction cache.
//!
//! Entries are keyed by a file's path and its content hash: a changed file is
//! re-parsed, an unchanged one is reused. The file also records an extractor
//! version, so a change in what extraction produces invalidates every entry
//! instead of silently mixing old and new shapes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::extract::Extracted;

pub const CACHE_FILE: &str = "repomap-cache.json";
const CACHE_VERSION: u32 = 1;
/// Bump when `Extracted`'s meaning changes.
const EXTRACTOR_VERSION: u32 = 1;

/// What a build reused and what it parsed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: usize,
    pub misses: usize,
    pub entries_loaded: usize,
    pub entries_written: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    extractor: u32,
    files: BTreeMap<String, CacheEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    sha256: String,
    extracted: Extracted,
}

/// The cache of one build, loaded from and saved to a directory.
#[derive(Debug, Default)]
pub struct MapCache {
    entries: BTreeMap<String, CacheEntry>,
}

impl MapCache {
    /// Read `<dir>/repomap-cache.json`. A missing, unreadable, corrupt or
    /// differently-versioned file is an empty cache, never an error: the cache
    /// may only save work.
    pub fn load(dir: &Path) -> MapCache {
        let Ok(bytes) = std::fs::read(dir.join(CACHE_FILE)) else {
            return MapCache::default();
        };
        let Ok(file) = serde_json::from_slice::<CacheFile>(&bytes) else {
            return MapCache::default();
        };
        if file.version != CACHE_VERSION || file.extractor != EXTRACTOR_VERSION {
            return MapCache::default();
        }
        MapCache {
            entries: file.files,
        }
    }

    /// The extraction of `key` if it was made from exactly these bytes.
    pub fn get(&self, key: &str, sha256: &str) -> Option<&Extracted> {
        self.entries
            .get(key)
            .filter(|entry| entry.sha256 == sha256)
            .map(|entry| &entry.extracted)
    }

    pub fn insert(&mut self, key: String, sha256: String, extracted: Extracted) {
        self.entries.insert(key, CacheEntry { sha256, extracted });
    }

    /// Drop entries of files that are no longer in the tree.
    pub fn retain(&mut self, keys: &BTreeSet<String>) {
        self.entries.retain(|key, _| keys.contains(key));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Write the cache atomically (a temporary name, then a rename).
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let file = CacheFile {
            version: CACHE_VERSION,
            extractor: EXTRACTOR_VERSION,
            files: self.entries.clone(),
        };
        let bytes = serde_json::to_vec(&file)?;
        let tmp = dir.join(format!("{CACHE_FILE}.tmp-{}", std::process::id()));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, dir.join(CACHE_FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Symbol, SymbolKind};

    fn extracted(name: &str) -> Extracted {
        Extracted {
            symbols: vec![Symbol {
                kind: SymbolKind::Struct,
                name: name.into(),
                signature: format!("struct {name}"),
            }],
            definitions: vec![name.into()],
            references: vec![],
        }
    }

    #[test]
    fn a_round_trip_reuses_only_matching_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = MapCache::load(dir.path());
        assert!(cache.is_empty());
        cache.insert("a.rs".into(), "hash-1".into(), extracted("A"));
        cache.save(dir.path()).unwrap();

        let cache = MapCache::load(dir.path());
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get("a.rs", "hash-1").unwrap().definitions, ["A"]);
        assert!(
            cache.get("a.rs", "hash-2").is_none(),
            "a changed file is a miss"
        );
        assert!(cache.get("b.rs", "hash-1").is_none());
    }

    #[test]
    fn a_corrupt_or_foreign_cache_is_empty_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CACHE_FILE), "not json").unwrap();
        assert!(MapCache::load(dir.path()).is_empty());
        std::fs::write(
            dir.path().join(CACHE_FILE),
            r#"{"version":99,"extractor":1,"files":{}}"#,
        )
        .unwrap();
        assert!(MapCache::load(dir.path()).is_empty());
    }

    #[test]
    fn retain_drops_vanished_files() {
        let mut cache = MapCache::default();
        cache.insert("a.rs".into(), "h".into(), extracted("A"));
        cache.insert("b.rs".into(), "h".into(), extracted("B"));
        cache.retain(&["a.rs".to_string()].into_iter().collect());
        assert_eq!(cache.len(), 1);
        assert!(cache.get("b.rs", "h").is_none());
    }
}
