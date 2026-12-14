//! The knowledge index: a **derived, rebuildable** projection of one validated vault scope,
//! stored under the `knowledge:` prefix in rally's own `kv` table (HO-42, `H-PK6`).
//!
//! `rally.db` stays authoritative for rally's own state; the vault stays authoritative for
//! knowledge. This index is neither: it is a cache of what the validator last saw, with
//! every row carrying provenance (scope, hash, observed at) so a reader can tell a stale
//! copy from a live one. Deleting every `knowledge:` row loses no note and no session —
//! [`rebuild`] regenerates the rows from the vault alone.
//!
//! Storage layout (one key per note plus one manifest per scope):
//!
//! ```text
//! knowledge:scope:<hash>:manifest    scope, project, vault directory name only, observed at, note count
//! knowledge:scope:<hash>:note:<rel>  one note: properties, freshness, content hash, excerpt
//! ```
//!
//! No absolute path, no note body and no credential is stored: the key carries the vault's
//! **directory name** only and the note's scope-relative path, so a dump of `rally.db` cannot
//! tell a reader where the vault lives on a machine.

use std::collections::BTreeMap;
use std::path::Path;

use rally_storage::Database;
use serde::{Deserialize, Serialize};

use crate::knowledge::validate::{self, Level, Rules};
use crate::knowledge::vault::VaultScope;
use crate::knowledge::{Date, Freshness};

/// Prefix of every key this module writes. Nothing outside it is read or written.
pub const PREFIX: &str = "knowledge:";
/// Maximum number of notes one scope may index. Past this the index is refused, not
/// silently truncated (a partial dashboard would look complete).
pub const MAX_NOTES: usize = 50_000;
/// Longest excerpt stored per note; the dashboard shows a line, never the body.
pub const MAX_EXCERPT: usize = 240;

/// A short, stable, non-secret digest (16 hex digits of the scope's project + directory name).
/// FNV-1a: enough to key a cache, never used for security.
pub fn scope_hash(project: &str, directory_name: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in project.bytes().chain(std::iter::once(0)).chain(directory_name.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn manifest_key(hash: &str) -> String {
    format!("{PREFIX}scope:{hash}:manifest")
}

fn note_key(hash: &str, path: &str) -> String {
    format!("{PREFIX}scope:{hash}:note:{path}")
}

/// One indexed note: the properties a list needs plus its provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedNote {
    /// Scope-relative path, `\` normalised to `/`.
    pub path: String,
    pub project: Option<String>,
    pub note_type: Option<String>,
    pub status: Option<String>,
    pub source: Option<String>,
    pub tags: Vec<String>,
    /// `fresh`, `stale` or `unknown`.
    pub freshness: String,
    /// Days since the newest recorded date, when known.
    pub age_days: Option<u64>,
    /// `sha256:<hex>` of the note file, so a reader can tell two copies apart.
    pub hash: String,
    /// First line of the body, truncated; never enough to reconstruct the note.
    pub excerpt: String,
    pub bytes: u64,
}

/// One scope's manifest: what was indexed, when, and how it went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub project: String,
    /// The vault directory **name** only, never its absolute path.
    pub vault: String,
    pub hash: String,
    /// Unix epoch milliseconds of the observation.
    pub observed_at: u64,
    /// The reference date freshness was computed against (`YYYY-MM-DD`).
    pub today: String,
    pub stale_after_days: i64,
    pub notes: usize,
    pub stale: usize,
    pub untyped: usize,
    pub errors: usize,
    pub warnings: usize,
}

/// A note summary straight from a validation run, before hashing.
fn freshness_label(freshness: &Freshness) -> (&'static str, Option<u64>) {
    match freshness {
        Freshness::Unknown => ("unknown", None),
        Freshness::Fresh { days } => ("fresh", Some((*days).max(0) as u64)),
        Freshness::Stale { days, .. } => ("stale", Some((*days).max(0) as u64)),
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The note's `source` and `tags`, read from the same frontmatter the validator parsed.
/// A read error is an empty pair, never an error: the index is a cache.
fn report_note_properties(scope: &VaultScope, path: &str) -> (Option<String>, Vec<String>) {
    let absolute = scope.directory.join(path);
    let Ok(text) = std::fs::read_to_string(&absolute) else { return (None, vec![]) };
    let Ok(document) = crate::knowledge::frontmatter::parse(&text) else { return (None, vec![]) };
    let source = document
        .get("source")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let tags = document.get("tags").map(|v| v.strings()).unwrap_or_default();
    (source, tags)
}

fn excerpt(path: &Path) -> String {
    let Ok(text) = std::fs::read_to_string(path) else { return String::new() };
    let mut line = "";
    let mut in_frontmatter = false;
    for (index, candidate) in text.lines().enumerate() {
        let trimmed = candidate.trim();
        if index == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" {
                in_frontmatter = false;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        line = candidate;
        break;
    }
    let chars: String = line.chars().take(MAX_EXCERPT).collect();
    if line.chars().count() > MAX_EXCERPT { format!("{chars}…") } else { chars }
}

/// Build the index rows for a scope from a validation report. Pure: no database, no clock.
///
/// `observed_at` is passed in so the row is reproducible in a test; `today` is the same
/// reference date the report used for freshness.
pub fn rows(scope: &VaultScope, report: &validate::Report, today: Date, observed_at: u64, stale_after_days: i64) -> anyhow::Result<(Manifest, Vec<IndexedNote>)> {
    if report.notes.len() > MAX_NOTES {
        anyhow::bail!("scope has {} notes, over the {MAX_NOTES}-note index cap", report.notes.len());
    }
    let project = report.notes.iter().find_map(|n| n.project.clone()).unwrap_or_default();
    let vault = scope
        .root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let hash = scope_hash(&project, &vault);
    let mut out = Vec::with_capacity(report.notes.len());
    let (mut stale, mut untyped) = (0, 0);
    for row in &report.notes {
        let (label, age) = freshness_label(&row.freshness);
        if label == "stale" {
            stale += 1;
        }
        let (source, tags) = report_note_properties(scope, &row.path);
        let absolute = scope.directory.join(&row.path);
        let bytes = std::fs::metadata(&absolute).map(|m| m.len()).unwrap_or(0);
        let digest = std::fs::read(&absolute).map(|b| format!("sha256:{}", hex_digest(&b))).unwrap_or_else(|_| "unreadable".to_string());
        if row.note_type.is_none() {
            untyped += 1;
        }
        out.push(IndexedNote {
            path: row.path.clone(),
            project: row.project.clone(),
            note_type: row.note_type.as_ref().map(|t| t.as_str()),
            status: row.status.map(|s| s.as_str().to_string()),
            source,
            tags,
            freshness: label.to_string(),
            age_days: age,
            hash: digest,
            excerpt: excerpt(&absolute),
            bytes,
        });
    }
    let manifest = Manifest {
        project,
        vault,
        hash,
        observed_at,
        today: format!("{:04}-{:02}-{:02}", today.year, today.month, today.day),
        stale_after_days,
        notes: out.len(),
        stale,
        untyped,
        errors: report.count(Level::Error),
        warnings: report.count(Level::Warn),
    };
    Ok((manifest, out))
}

/// Validate and index a scope in one step, then write the rows to `kv`. This is the only
/// function in the module that writes, and it writes **only** `knowledge:` keys in rally's
/// own database — never the vault.
pub fn refresh(db: &Database, scope: &VaultScope, rules: &Rules, observed_at: u64) -> anyhow::Result<Manifest> {
    let report = validate::validate(scope, rules);
    let (manifest, notes) = rows(scope, &report, rules.today, observed_at, rules.stale_after_days)?;
    let hash = manifest.hash.clone();
    let note_prefix = format!("{PREFIX}scope:{hash}:note:");
    // Rebuild this scope's note rows: remove rows whose note disappeared, then write all.
    for (key, _) in db.kv_scan_all(&note_prefix, 1_000, MAX_NOTES)? {
        db.kv_remove(&key)?;
    }
    for note in &notes {
        db.kv_set(&note_key(&hash, &note.path), &serde_json::to_value(note)?)?;
    }
    db.kv_set(&manifest_key(&hash), &serde_json::to_value(&manifest)?)?;
    Ok(manifest)
}

/// Rebuild one scope from the vault and rewrite its rows. Same as [`refresh`]; named for the
/// "derived and rebuildable" property: deleting the index first changes nothing a refresh
/// cannot restore.
pub fn rebuild(db: &Database, scope: &VaultScope, rules: &Rules, observed_at: u64) -> anyhow::Result<Manifest> {
    refresh(db, scope, rules, observed_at)
}

/// Every indexed note of one scope, in path order.
pub fn notes(db: &Database, hash: &str) -> anyhow::Result<Vec<IndexedNote>> {
    let prefix = format!("{PREFIX}scope:{hash}:note:");
    let mut out = Vec::new();
    for (_, value) in db.kv_scan_all(&prefix, 1_000, MAX_NOTES)? {
        if let Ok(note) = serde_json::from_value::<IndexedNote>(value) {
            out.push(note);
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// One scope's manifest, when it was indexed.
pub fn manifest(db: &Database, hash: &str) -> anyhow::Result<Option<Manifest>> {
    Ok(db.kv_get(&manifest_key(hash))?.and_then(|v| serde_json::from_value(v).ok()))
}

/// Every indexed scope's manifest, sorted by project then vault name.
pub fn manifests(db: &Database) -> anyhow::Result<Vec<Manifest>> {
    let mut out = Vec::new();
    for (_, value) in db.kv_scan_all(&format!("{PREFIX}scope:"), 1_000, MAX_NOTES)? {
        if let Ok(manifest) = serde_json::from_value::<Manifest>(value) {
            out.push(manifest);
        }
    }
    out.sort_by(|a, b| a.project.cmp(&b.project).then(a.vault.cmp(&b.vault)));
    out.dedup_by(|a, b| a.hash == b.hash);
    Ok(out)
}

/// Remove one scope's rows. Notes are untouched; this only forgets the cache.
pub fn forget(db: &Database, hash: &str) -> anyhow::Result<usize> {
    let prefix = format!("{PREFIX}scope:{hash}:");
    let mut removed = 0;
    for (key, _) in db.kv_scan_all(&prefix, 1_000, MAX_NOTES)? {
        db.kv_remove(&key)?;
        removed += 1;
    }
    Ok(removed)
}

/// Tag counts across one scope, for the dashboard.
pub fn tag_counts(notes: &[IndexedNote]) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for note in notes {
        for tag in &note.tags {
            *out.entry(tag.clone()).or_insert(0) += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            hex_digest(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex_digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex_digest(b"the quick brown fox jumps over the lazy dog"),
            "05c6e08f1d9fdafa03147fcb8f82f124c76d2f70e3d989dc8aadb5e7d7450bec"
        );
    }

    #[test]
    fn a_scope_hash_is_stable_and_secret_free() {
        let a = scope_hash("alpha", "Work Vault");
        assert_eq!(a, scope_hash("alpha", "Work Vault"));
        assert_ne!(a, scope_hash("beta", "Work Vault"));
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
