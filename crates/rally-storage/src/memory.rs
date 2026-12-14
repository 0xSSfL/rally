//! rally-owned memory store (HO-21): entries live in rally's own database and are
//! materialized as a Markdown tree under rally's data directory.
//!
//! The database is authoritative. Every write is one row in `memory_entry` (plus its
//! `memory_fts` index row), and the files under `<data>/memory/` are a derived view
//! that [`rebuild`] can regenerate. Nothing here reads another application's storage,
//! and the store never holds live session, team or task state.
//!
//! Policy (budgets, secret redaction, injection scanning, the frozen per-session
//! facts block) lives in `rally_core::memory`; this module is the dumb, testable
//! persistence layer it calls.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::{now_ms, Database};

/// Directory under rally's data dir that holds the materialized tree.
pub const MEMORY_DIR: &str = "memory";

/// The schema is additive and idempotent. It is applied by `migrate::apply` on every
/// open instead of a versioned migration, so a database written before HO-21 gains it
/// without touching the upstream-compatible migration list.
pub fn ensure_schema(db: &Database) -> anyhow::Result<()> {
    db.with(|c| {
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS memory_entry (
                id TEXT PRIMARY KEY,
                scope TEXT NOT NULL,
                project_id TEXT NOT NULL DEFAULT '',
                tier TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                content TEXT NOT NULL,
                source TEXT NOT NULL DEFAULT '',
                source_session TEXT NOT NULL DEFAULT '',
                redactions INTEGER NOT NULL DEFAULT 0,
                created INTEGER NOT NULL,
                updated INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS memory_scope_idx ON memory_entry(scope, project_id, tier, created, id);
            CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(id UNINDEXED, title, content);
            CREATE TABLE IF NOT EXISTS memory_proposal (
                id TEXT PRIMARY KEY,
                scope TEXT NOT NULL,
                project_id TEXT NOT NULL DEFAULT '',
                target_id TEXT,
                base_revision INTEGER NOT NULL DEFAULT 0,
                base_hash TEXT NOT NULL DEFAULT '',
                tier TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                content TEXT NOT NULL,
                source TEXT NOT NULL DEFAULT '',
                source_session TEXT NOT NULL DEFAULT '',
                source_path TEXT NOT NULL DEFAULT '',
                source_hash TEXT NOT NULL DEFAULT '',
                reason TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL,
                conflict TEXT NOT NULL DEFAULT '',
                created INTEGER NOT NULL,
                resolved_at INTEGER NOT NULL DEFAULT 0,
                resolution TEXT NOT NULL DEFAULT ''
            );
            CREATE INDEX IF NOT EXISTS memory_proposal_scope_idx ON memory_proposal(scope, project_id, status, created);
            CREATE INDEX IF NOT EXISTS memory_proposal_target_idx ON memory_proposal(target_id, status);",
        )?;
        // HO-23 provenance is additive: an older database gains the columns here, and rows
        // written before them keep empty provenance (never a guessed source).
        let mut have: Vec<String> =
            c.prepare("PRAGMA table_info(memory_entry)")?.query_map([], |r| r.get(1))?.collect::<Result<_, _>>()?;
        for (name, decl) in [
            ("source_path", "TEXT NOT NULL DEFAULT ''"),
            ("source_hash", "TEXT NOT NULL DEFAULT ''"),
            ("source_mtime", "INTEGER NOT NULL DEFAULT 0"),
            ("observed_at", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !have.iter().any(|c| c == name) {
                c.execute_batch(&format!("ALTER TABLE memory_entry ADD COLUMN {name} {decl}"))?;
                have.push(name.to_string());
            }
        }
        // An entry written before `observed_at` existed was observed when it was created.
        c.execute("UPDATE memory_entry SET observed_at = created WHERE observed_at = 0", [])?;
        Ok(())
    })?;
    Ok(())
}

/// Which store an entry belongs to: the user's global memory or one project's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    Global,
    Project(String),
}

impl Scope {
    /// The `(scope, project_id)` pair stored in the row.
    pub fn parts(&self) -> (&'static str, &str) {
        match self {
            Scope::Global => ("global", ""),
            Scope::Project(id) => ("project", id),
        }
    }

    pub fn from_parts(scope: &str, project_id: &str) -> Option<Self> {
        match scope {
            "global" => Some(Scope::Global),
            "project" if !project_id.is_empty() => Some(Scope::Project(project_id.to_string())),
            _ => None,
        }
    }

    /// The directory this scope's Markdown lives in, relative to the memory root.
    /// A project id is made filesystem-safe; when it had to be changed, a short hash
    /// keeps two different ids from sharing one directory.
    pub fn directory(&self) -> String {
        match self {
            Scope::Global => "global".into(),
            Scope::Project(id) => {
                let safe: String = id
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                    .collect();
                if safe == *id && !safe.is_empty() {
                    format!("projects/{safe}")
                } else {
                    format!("projects/{}-{}", if safe.is_empty() { "unknown" } else { &safe }, short_hash(id))
                }
            }
        }
    }
}

fn short_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")[..8].to_string()
}

/// The two cost tiers: a small always-in-context facts block, and searchable history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Facts,
    History,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Facts => "facts",
            Tier::History => "history",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "facts" => Some(Tier::Facts),
            "history" => Some(Tier::History),
            _ => None,
        }
    }
}

/// One stored memory entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub scope: Scope,
    pub tier: Tier,
    pub title: String,
    pub content: String,
    /// Provenance of the write: `tool`, `manual`, `import`, …
    pub source: String,
    /// The session that wrote it, when known.
    pub source_session: String,
    /// For imported knowledge: the external path it came from (`label/relative`), the hash of
    /// the source text at import time and the source's mtime. Empty for native memory.
    pub source_path: String,
    pub source_hash: String,
    pub source_mtime: i64,
    /// When the content was observed (an import) or written. `0` only on rows from before
    /// HO-23, which `ensure_schema` backfills from `created`.
    pub observed_at: i64,
    /// How many secret-shaped spans were redacted before storage.
    pub redactions: u32,
    pub created: i64,
    pub updated: i64,
}

/// A new entry to store. Content must already be redacted and scanned by the caller.
#[derive(Debug, Clone)]
pub struct NewEntry<'a> {
    pub scope: &'a Scope,
    pub tier: Tier,
    pub title: &'a str,
    pub content: &'a str,
    pub source: &'a str,
    pub source_session: &'a str,
    pub source_path: &'a str,
    pub source_hash: &'a str,
    pub source_mtime: i64,
    pub observed_at: i64,
    pub redactions: u32,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
    let scope: String = r.get(1)?;
    let project: String = r.get(2)?;
    let tier: String = r.get(3)?;
    let id: String = r.get(0)?;
    Ok(Entry {
        scope: Scope::from_parts(&scope, &project)
            .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, format!("unknown memory scope {scope}/{project}").into()))?,
        id,
        tier: Tier::parse(&tier)
            .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, format!("unknown memory tier {tier}").into()))?,
        title: r.get(4)?,
        content: r.get(5)?,
        source: r.get(6)?,
        source_session: r.get(7)?,
        redactions: r.get::<_, i64>(8)? as u32,
        created: r.get(9)?,
        updated: r.get(10)?,
        source_path: r.get(11)?,
        source_hash: r.get(12)?,
        source_mtime: r.get(13)?,
        observed_at: r.get(14)?,
    })
}

const COLUMNS: &str = "id, scope, project_id, tier, title, content, source, source_session, redactions, created, updated, source_path, source_hash, source_mtime, observed_at";

/// The same columns, qualified for the FTS join where both tables have `id`.
const ENTRY_COLUMNS: &str = "memory_entry.id, memory_entry.scope, memory_entry.project_id, memory_entry.tier, memory_entry.title, memory_entry.content, memory_entry.source, memory_entry.source_session, memory_entry.redactions, memory_entry.created, memory_entry.updated, memory_entry.source_path, memory_entry.source_hash, memory_entry.source_mtime, memory_entry.observed_at";

/// Store one entry and index it. Returns the stored row.
pub fn insert(db: &Database, new: &NewEntry<'_>) -> anyhow::Result<Entry> {
    let id: String = db.with(|c| c.query_row("SELECT 'mem_' || lower(hex(randomblob(12)))", [], |r| r.get(0)))?;
    let now = now_ms();
    let (scope, project) = new.scope.parts();
    db.with(|c| {
        c.execute(
            "INSERT INTO memory_entry (id, scope, project_id, tier, title, content, source, source_session, redactions, created, updated, source_path, source_hash, source_mtime, observed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, ?11, ?12, ?13, ?14)",
            params![
                id,
                scope,
                project,
                new.tier.as_str(),
                new.title,
                new.content,
                new.source,
                new.source_session,
                new.redactions as i64,
                now,
                new.source_path,
                new.source_hash,
                new.source_mtime,
                if new.observed_at > 0 { new.observed_at } else { now }
            ],
        )?;
        c.execute(
            "INSERT INTO memory_fts (id, title, content) VALUES (?1, ?2, ?3)",
            params![id, new.title, new.content],
        )
    })?;
    get(db, &id)?.ok_or_else(|| anyhow::anyhow!("memory entry vanished after insert"))
}

/// One entry by id, whatever its scope.
pub fn get(db: &Database, id: &str) -> anyhow::Result<Option<Entry>> {
    db.with(|c| {
        c.query_row(&format!("SELECT {COLUMNS} FROM memory_entry WHERE id = ?"), [id], |r| row(r)).optional()
    })
    .map_err(Into::into)
}

/// Every entry of one scope (all tiers, or one), oldest first.
pub fn list(db: &Database, scope: &Scope, tier: Option<Tier>) -> anyhow::Result<Vec<Entry>> {
    let (kind, project) = scope.parts();
    db.with(|c| {
        let mut s = c.prepare(&format!(
            "SELECT {COLUMNS} FROM memory_entry WHERE scope = ?1 AND project_id = ?2 AND (?3 IS NULL OR tier = ?3) ORDER BY created ASC, id ASC"
        ))?;
        s.query_map(params![kind, project, tier.map(Tier::as_str)], |r| row(r))?.collect()
    })
    .map_err(Into::into)
}

/// The scopes that hold at least one entry.
pub fn scopes(db: &Database) -> anyhow::Result<Vec<Scope>> {
    let rows: Vec<(String, String)> = db.with(|c| {
        let mut s = c.prepare("SELECT DISTINCT scope, project_id FROM memory_entry ORDER BY scope, project_id")?;
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    })?;
    Ok(rows.iter().filter_map(|(s, p)| Scope::from_parts(s, p)).collect())
}

/// Character count and entry count of a scope, used by the hard caps.
pub fn size(db: &Database, scope: &Scope) -> anyhow::Result<(u64, u64)> {
    let (kind, project) = scope.parts();
    db.with(|c| {
        c.query_row(
            "SELECT coalesce(sum(length(content) + length(title)), 0), count(*) FROM memory_entry WHERE scope = ?1 AND project_id = ?2",
            params![kind, project],
            |r| Ok((r.get::<_, i64>(0)? as u64, r.get::<_, i64>(1)? as u64)),
        )
    })
    .map_err(Into::into)
}

/// Full-text search over the visible scopes (the user's global store plus, when given,
/// one project). Ranked by FTS5 relevance, capped at `limit`.
pub fn search(db: &Database, project: Option<&str>, query: &str, limit: usize) -> anyhow::Result<Vec<Entry>> {
    let Some(match_query) = fts_query(query) else { return Ok(Vec::new()) };
    let (scope_sql, args): (&str, Vec<String>) = match project {
        Some(p) => ("(memory_entry.scope = 'global' OR (memory_entry.scope = 'project' AND memory_entry.project_id = ?))", vec![p.to_string()]),
        None => ("memory_entry.scope = 'global'", vec![]),
    };
    let limit = limit.clamp(1, 100) as i64;
    db.with(|c| {
        let sql = format!(
            "SELECT {ENTRY_COLUMNS} FROM memory_fts JOIN memory_entry ON memory_entry.id = memory_fts.id
             WHERE memory_fts MATCH ? AND {scope_sql}
             ORDER BY rank LIMIT ?"
        );
        let mut s = c.prepare(&sql)?;
        let mut values: Vec<rusqlite::types::Value> = vec![match_query.into()];
        values.extend(args.into_iter().map(rusqlite::types::Value::Text));
        values.push(limit.into());
        s.query_map(rusqlite::params_from_iter(values), |r| row(r))?.collect()
    })
    .map_err(Into::into)
}

/// Turn free text into a conservative FTS5 query: alphanumeric terms, each a prefix,
/// joined with AND. Nothing the user types can become FTS syntax.
fn fts_query(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{t}\"*"))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" AND "))
}

/// Replace an entry's content (the caller has already redacted and scanned it).
pub fn update_content(db: &Database, id: &str, title: &str, content: &str, redactions: u32) -> anyhow::Result<bool> {
    let now = now_ms();
    let changed = db.with(|c| {
        let n = c.execute(
            "UPDATE memory_entry SET title = ?2, content = ?3, redactions = ?4, updated = ?5 WHERE id = ?1",
            params![id, title, content, redactions as i64, now],
        )?;
        if n > 0 {
            c.execute("DELETE FROM memory_fts WHERE id = ?", [id])?;
            c.execute("INSERT INTO memory_fts (id, title, content) VALUES (?1, ?2, ?3)", params![id, title, content])?;
        }
        Ok::<_, rusqlite::Error>(n > 0)
    })?;
    Ok(changed)
}

/// The imported entry one external path already produced in this scope, if any.
pub fn find_by_source(db: &Database, scope: &Scope, source_path: &str) -> anyhow::Result<Option<Entry>> {
    let (kind, project) = scope.parts();
    db.with(|c| {
        c.query_row(
            &format!("SELECT {COLUMNS} FROM memory_entry WHERE scope = ?1 AND project_id = ?2 AND source_path = ?3 ORDER BY created DESC LIMIT 1"),
            params![kind, project, source_path],
            |r| row(r),
        )
        .optional()
    })
    .map_err(Into::into)
}

/// Refresh an imported entry from its source: new title, content and provenance, same id.
#[allow(clippy::too_many_arguments)]
pub fn update_imported(
    db: &Database,
    id: &str,
    title: &str,
    content: &str,
    source_hash: &str,
    source_mtime: i64,
    observed_at: i64,
    redactions: u32,
) -> anyhow::Result<bool> {
    let now = now_ms();
    let changed = db.with(|c| {
        let n = c.execute(
            "UPDATE memory_entry SET title = ?2, content = ?3, source_hash = ?4, source_mtime = ?5, observed_at = ?6, redactions = ?7, updated = ?8 WHERE id = ?1",
            params![id, title, content, source_hash, source_mtime, observed_at, redactions as i64, now],
        )?;
        if n > 0 {
            c.execute("DELETE FROM memory_fts WHERE id = ?", [id])?;
            c.execute("INSERT INTO memory_fts (id, title, content) VALUES (?1, ?2, ?3)", params![id, title, content])?;
        }
        Ok::<_, rusqlite::Error>(n > 0)
    })?;
    Ok(changed)
}

/// One proposed memory change, awaiting a human decision. Proposing never applies it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: String,
    pub scope: Scope,
    /// The entry an update would change; `None` proposes a new entry.
    pub target_id: Option<String>,
    /// The target's `updated` value when the proposal was made.
    pub base_revision: i64,
    /// The target's content hash when the proposal was made (detects a same-ms change).
    pub base_hash: String,
    pub tier: Tier,
    pub title: String,
    pub content: String,
    pub source: String,
    pub source_session: String,
    pub source_path: String,
    pub source_hash: String,
    pub reason: String,
    pub status: ProposalStatus,
    /// Why the proposal cannot be applied as-is, when it cannot.
    pub conflict: String,
    pub created: i64,
    pub resolved_at: i64,
    pub resolution: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProposalStatus {
    /// Waiting for a human.
    Pending,
    /// The target changed since the proposal; both are kept until a human decides.
    Conflict,
    Approved,
    Rejected,
    /// Another proposal for the same target was decided first.
    Superseded,
}

impl ProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ProposalStatus::Pending => "pending",
            ProposalStatus::Conflict => "conflict",
            ProposalStatus::Approved => "approved",
            ProposalStatus::Rejected => "rejected",
            ProposalStatus::Superseded => "superseded",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(ProposalStatus::Pending),
            "conflict" => Some(ProposalStatus::Conflict),
            "approved" => Some(ProposalStatus::Approved),
            "rejected" => Some(ProposalStatus::Rejected),
            "superseded" => Some(ProposalStatus::Superseded),
            _ => None,
        }
    }

    /// Still reviewable.
    pub fn open(self) -> bool {
        matches!(self, ProposalStatus::Pending | ProposalStatus::Conflict)
    }
}

/// A new proposal. The caller has already validated and cleaned the content.
#[derive(Debug, Clone)]
pub struct NewProposal<'a> {
    pub scope: &'a Scope,
    pub target_id: Option<&'a str>,
    pub base_revision: i64,
    pub base_hash: &'a str,
    pub tier: Tier,
    pub title: &'a str,
    pub content: &'a str,
    pub source: &'a str,
    pub source_session: &'a str,
    pub source_path: &'a str,
    pub source_hash: &'a str,
    pub reason: &'a str,
}

const PROPOSAL_COLUMNS: &str = "id, scope, project_id, target_id, base_revision, base_hash, tier, title, content, source, source_session, source_path, source_hash, reason, status, conflict, created, resolved_at, resolution";

fn proposal_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Proposal> {
    let scope: String = r.get(1)?;
    let project: String = r.get(2)?;
    let tier: String = r.get(6)?;
    let status: String = r.get(14)?;
    Ok(Proposal {
        id: r.get(0)?,
        scope: Scope::from_parts(&scope, &project)
            .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, format!("unknown memory scope {scope}/{project}").into()))?,
        target_id: r.get(3)?,
        base_revision: r.get(4)?,
        base_hash: r.get(5)?,
        tier: Tier::parse(&tier)
            .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, format!("unknown memory tier {tier}").into()))?,
        title: r.get(7)?,
        content: r.get(8)?,
        source: r.get(9)?,
        source_session: r.get(10)?,
        source_path: r.get(11)?,
        source_hash: r.get(12)?,
        reason: r.get(13)?,
        status: ProposalStatus::parse(&status)
            .ok_or_else(|| rusqlite::Error::FromSqlConversionFailure(14, rusqlite::types::Type::Text, format!("unknown proposal status {status}").into()))?,
        conflict: r.get(15)?,
        created: r.get(16)?,
        resolved_at: r.get(17)?,
        resolution: r.get(18)?,
    })
}

/// Record a proposal. It changes no memory entry.
pub fn propose(db: &Database, new: &NewProposal<'_>) -> anyhow::Result<Proposal> {
    let id: String = db.with(|c| c.query_row("SELECT 'prp_' || lower(hex(randomblob(12)))", [], |r| r.get(0)))?;
    let now = now_ms();
    let (scope, project) = new.scope.parts();
    db.with(|c| {
        c.execute(
            "INSERT INTO memory_proposal (id, scope, project_id, target_id, base_revision, base_hash, tier, title, content, source, source_session, source_path, source_hash, reason, status, created)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 'pending', ?15)",
            params![
                id, scope, project, new.target_id, new.base_revision, new.base_hash, new.tier.as_str(),
                new.title, new.content, new.source, new.source_session, new.source_path, new.source_hash,
                new.reason, now
            ],
        )
    })?;
    proposal(db, &id)?.ok_or_else(|| anyhow::anyhow!("memory proposal vanished after insert"))
}

pub fn proposal(db: &Database, id: &str) -> anyhow::Result<Option<Proposal>> {
    db.with(|c| c.query_row(&format!("SELECT {PROPOSAL_COLUMNS} FROM memory_proposal WHERE id = ?"), [id], proposal_row).optional())
        .map_err(Into::into)
}

/// One scope's proposals, oldest first, optionally only one status.
pub fn proposals(db: &Database, scope: &Scope, status: Option<ProposalStatus>) -> anyhow::Result<Vec<Proposal>> {
    let (kind, project) = scope.parts();
    db.with(|c| {
        let mut s = c.prepare(&format!(
            "SELECT {PROPOSAL_COLUMNS} FROM memory_proposal WHERE scope = ?1 AND project_id = ?2 AND (?3 IS NULL OR status = ?3) ORDER BY created ASC, id ASC"
        ))?;
        s.query_map(params![kind, project, status.map(ProposalStatus::as_str)], proposal_row)?.collect()
    })
    .map_err(Into::into)
}

/// Every still-open proposal for one target entry.
pub fn open_proposals_for_target(db: &Database, target_id: &str) -> anyhow::Result<Vec<Proposal>> {
    db.with(|c| {
        let mut s = c.prepare(&format!(
            "SELECT {PROPOSAL_COLUMNS} FROM memory_proposal WHERE target_id = ?1 AND status IN ('pending','conflict') ORDER BY created ASC, id ASC"
        ))?;
        s.query_map([target_id], proposal_row)?.collect()
    })
    .map_err(Into::into)
}

/// Move a proposal to its terminal (or conflict) state. An open status leaves
/// `resolved_at` at zero: a conflict is not a resolution.
pub fn resolve_proposal(db: &Database, id: &str, status: ProposalStatus, conflict: &str, resolution: &str) -> anyhow::Result<bool> {
    let now = now_ms();
    let resolved = if status.open() { 0 } else { now };
    let n = db.with(|c| {
        c.execute(
            "UPDATE memory_proposal SET status = ?2, conflict = ?3, resolution = ?4, resolved_at = ?5 WHERE id = ?1",
            params![id, status.as_str(), conflict, resolution, resolved],
        )
    })?;
    Ok(n > 0)
}

/// After one proposal for a target is decided, the others for that target are superseded:
/// they were written against a state that no longer exists.
pub fn supersede_open_proposals(db: &Database, target_id: &str, keep_id: &str) -> anyhow::Result<usize> {
    let now = now_ms();
    let n = db.with(|c| {
        c.execute(
            "UPDATE memory_proposal SET status = 'superseded', resolution = ?3, resolved_at = ?4 WHERE target_id = ?1 AND id != ?2 AND status IN ('pending','conflict')",
            params![target_id, keep_id, format!("superseded by {keep_id}"), now],
        )
    })?;
    Ok(n)
}

/// Delete one entry. Returns whether a row existed.
pub fn remove(db: &Database, id: &str) -> anyhow::Result<bool> {
    let n = db.with(|c| {
        let n = c.execute("DELETE FROM memory_entry WHERE id = ?", [id])?;
        c.execute("DELETE FROM memory_fts WHERE id = ?", [id])?;
        Ok::<_, rusqlite::Error>(n)
    })?;
    Ok(n > 0)
}

/// The memory root for this database: `<data dir>/memory`, beside `rally.db`.
pub fn root_for(db: &Database) -> Option<PathBuf> {
    db.path.parent().filter(|p| !p.as_os_str().is_empty()).map(|p| p.join(MEMORY_DIR))
}

/// Materialize one scope's Markdown tree from the database: `MEMORY.md` (the facts
/// block plus a history index) and one file per history entry. Stale files are removed.
pub fn materialize(db: &Database, root: &Path, scope: &Scope) -> anyhow::Result<()> {
    let dir = root.join(scope.directory());
    let history_dir = dir.join("history");
    fs::create_dir_all(&history_dir)?;
    let facts = list(db, scope, Some(Tier::Facts))?;
    let history = list(db, scope, Some(Tier::History))?;

    let mut index = String::new();
    index.push_str("# rally memory\n\n");
    index.push_str("Derived from rally.db; rebuilt on every write. Facts are the always-in-context block, history is loaded on demand.\n\n");
    index.push_str("## Facts\n\n");
    if facts.is_empty() {
        index.push_str("(none)\n");
    }
    for e in &facts {
        index.push_str(&format!("- **{}** `[{}]`\n", one_line(&e.title), e.id));
        for line in e.content.lines() {
            index.push_str(&format!("  {line}\n"));
        }
    }
    index.push_str("\n## History\n\n");
    if history.is_empty() {
        index.push_str("(none)\n");
    }
    for e in &history {
        index.push_str(&format!("- [{}](history/{}.md) · {}\n", one_line(&e.title), e.id, e.created));
    }
    write_atomic(&dir.join("MEMORY.md"), index.as_bytes())?;

    let mut keep: Vec<String> = Vec::new();
    for e in &history {
        let name = format!("{}.md", e.id);
        let body = format!(
            "---\nid: {}\ntier: history\ncreated: {}\nupdated: {}\nsource: {}\nredactions: {}\n---\n\n# {}\n\n{}\n",
            e.id, e.created, e.updated, e.source, e.redactions, one_line(&e.title), e.content
        );
        write_atomic(&history_dir.join(&name), body.as_bytes())?;
        keep.push(name);
    }
    if let Ok(read) = fs::read_dir(&history_dir) {
        for item in read.flatten() {
            let name = item.file_name().to_string_lossy().to_string();
            if name.ends_with(".md") && !keep.contains(&name) {
                let _ = fs::remove_file(item.path());
            }
        }
    }
    Ok(())
}

/// Delete the whole materialized tree and regenerate it from the database. This is the
/// proof that the files are derived: nothing in them is lost by deleting them.
pub fn rebuild(db: &Database, root: &Path) -> anyhow::Result<()> {
    if root.file_name().and_then(|n| n.to_str()) != Some(MEMORY_DIR) {
        anyhow::bail!("refusing to rebuild: {} is not a rally memory directory", root.display());
    }
    if root.exists() {
        fs::remove_dir_all(root)?;
    }
    for scope in scopes(db)? {
        materialize(db, root, &scope)?;
    }
    Ok(())
}

fn one_line(s: &str) -> String {
    s.replace('\n', " ").trim().to_string()
}

/// Write through a temporary file so a reader never sees half a document.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry<'a>(scope: &'a Scope, tier: Tier, title: &'a str, content: &'a str) -> NewEntry<'a> {
        NewEntry {
            scope,
            tier,
            title,
            content,
            source: "test",
            source_session: "ses_test",
            source_path: "",
            source_hash: "",
            source_mtime: 0,
            observed_at: 0,
            redactions: 0,
        }
    }

    #[test]
    fn stores_searches_updates_and_removes() {
        let db = Database::memory().unwrap();
        let scope = Scope::Project("prj_one".into());
        let a = insert(&db, &entry(&scope, Tier::Facts, "prefers tabs", "the user prefers tabs in Rust")).unwrap();
        let b = insert(&db, &entry(&scope, Tier::History, "old decision", "we chose SQLite for the store")).unwrap();
        assert_eq!(list(&db, &scope, None).unwrap().len(), 2);
        assert_eq!(list(&db, &scope, Some(Tier::Facts)).unwrap(), vec![a.clone()]);

        let hits = search(&db, Some("prj_one"), "SQLite", 10).unwrap();
        assert_eq!(hits.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [b.id.as_str()]);
        // Prefix search works and other projects do not leak in.
        assert_eq!(search(&db, Some("prj_one"), "pref", 10).unwrap().len(), 1);
        assert!(search(&db, Some("prj_other"), "SQLite", 10).unwrap().is_empty());

        assert!(update_content(&db, &b.id, "old decision", "we chose SQLite for the store and the index", 0).unwrap());
        assert_eq!(search(&db, Some("prj_one"), "index", 10).unwrap().len(), 1);
        assert!(remove(&db, &b.id).unwrap());
        assert!(!remove(&db, &b.id).unwrap());
        assert!(search(&db, Some("prj_one"), "index", 10).unwrap().is_empty());
    }

    #[test]
    fn an_older_entry_table_gains_the_provenance_columns() {
        let db = Database::memory().unwrap();
        let e = insert(&db, &entry(&Scope::Global, Tier::History, "old", "written before HO-23")).unwrap();
        db.with(|c| {
            c.execute_batch(
                "ALTER TABLE memory_entry DROP COLUMN source_path;
                 ALTER TABLE memory_entry DROP COLUMN source_hash;
                 ALTER TABLE memory_entry DROP COLUMN source_mtime;
                 ALTER TABLE memory_entry DROP COLUMN observed_at;",
            )
        })
        .unwrap();
        ensure_schema(&db).unwrap();
        let cols: Vec<String> = db
            .with(|c| {
                let mut s = c.prepare("PRAGMA table_info(memory_entry)")?;
                s.query_map([], |r| r.get(1))?.collect()
            })
            .unwrap();
        for name in ["source_path", "source_hash", "source_mtime", "observed_at"] {
            assert!(cols.iter().any(|c| c == name), "{name} missing from {cols:?}");
        }
        // The observation time of a pre-HO-23 row is when it was created.
        let back = get(&db, &e.id).unwrap().unwrap();
        assert_eq!(back.observed_at, back.created);
        assert_eq!(back.source_path, "");
    }

    fn new_proposal<'a>(scope: &'a Scope, target: Option<&'a str>, content: &'a str) -> NewProposal<'a> {
        NewProposal {
            scope,
            target_id: target,
            base_revision: 1,
            base_hash: "h",
            tier: Tier::History,
            title: "t",
            content,
            source: "tool",
            source_session: "s",
            source_path: "",
            source_hash: "",
            reason: "because",
        }
    }

    #[test]
    fn proposals_are_stored_reviewed_and_superseded() {
        let db = Database::memory().unwrap();
        let scope = Scope::Global;
        let target = insert(&db, &entry(&scope, Tier::History, "t", "base")).unwrap();
        let p1 = propose(&db, &new_proposal(&scope, Some(&target.id), "first")).unwrap();
        let p2 = propose(&db, &new_proposal(&scope, Some(&target.id), "second")).unwrap();
        assert_eq!(proposals(&db, &scope, Some(ProposalStatus::Pending)).unwrap().len(), 2);
        assert_eq!(open_proposals_for_target(&db, &target.id).unwrap().len(), 2);
        assert_eq!(proposal(&db, &p1.id).unwrap().unwrap().status, ProposalStatus::Pending);
        // Deciding one supersedes the other for the same target.
        assert!(resolve_proposal(&db, &p1.id, ProposalStatus::Approved, "", "approved").unwrap());
        assert_eq!(supersede_open_proposals(&db, &target.id, &p1.id).unwrap(), 1);
        assert_eq!(proposal(&db, &p2.id).unwrap().unwrap().status, ProposalStatus::Superseded);
        // A conflict is still open and is not a resolution.
        let p3 = propose(&db, &new_proposal(&scope, None, "third")).unwrap();
        assert!(resolve_proposal(&db, &p3.id, ProposalStatus::Conflict, "target moved", "approval refused").unwrap());
        let p3 = proposal(&db, &p3.id).unwrap().unwrap();
        assert_eq!(p3.status, ProposalStatus::Conflict);
        assert_eq!(p3.resolved_at, 0);
        assert!(p3.status.open());
        // Scoped: another project never sees them.
        assert!(proposals(&db, &Scope::Project("prj_x".into()), None).unwrap().is_empty());
    }

    #[test]
    fn provenance_round_trips_and_is_found_by_source_scope() {
        let db = Database::memory().unwrap();
        let scope = Scope::Project("prj_p".into());
        let mut new = entry(&scope, Tier::History, "note", "body");
        new.source_path = "work/architecture.md";
        new.source_hash = "abc123";
        new.source_mtime = 42;
        new.observed_at = 43;
        let e = insert(&db, &new).unwrap();
        assert_eq!(e.source_path, "work/architecture.md");
        assert_eq!(e.source_hash, "abc123");
        assert_eq!(e.source_mtime, 42);
        assert_eq!(e.observed_at, 43);
        assert_eq!(find_by_source(&db, &scope, "work/architecture.md").unwrap().unwrap().id, e.id);
        assert!(find_by_source(&db, &scope, "work/other.md").unwrap().is_none());
        // Another project never sees another project's imported entry.
        assert!(find_by_source(&db, &Scope::Project("prj_q".into()), "work/architecture.md").unwrap().is_none());
        // The row is refreshed in place, and the search index follows.
        assert!(update_imported(&db, &e.id, "note", "body v2", "def456", 50, 51, 1).unwrap());
        let e2 = get(&db, &e.id).unwrap().unwrap();
        assert_eq!(
            (e2.content.as_str(), e2.source_hash.as_str(), e2.source_mtime, e2.observed_at, e2.redactions),
            ("body v2", "def456", 50, 51, 1)
        );
        assert_eq!(search(&db, Some("prj_p"), "v2", 10).unwrap().len(), 1);
        assert_eq!(search(&db, Some("prj_p"), "body", 10).unwrap().len(), 1, "the update did not duplicate the FTS row");
    }

    #[test]
    fn scope_size_counts_titles_and_content() {        let db = Database::memory().unwrap();
        let scope = Scope::Global;
        assert_eq!(size(&db, &scope).unwrap(), (0, 0));
        insert(&db, &entry(&scope, Tier::History, "ab", "cde")).unwrap();
        assert_eq!(size(&db, &scope).unwrap(), (5, 1));
    }

    #[test]
    fn the_markdown_tree_is_derived_and_rebuildable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(MEMORY_DIR);
        let db = Database::memory().unwrap();
        let global = Scope::Global;
        let project = Scope::Project("prj/a b".into());
        insert(&db, &entry(&global, Tier::Facts, "name", "Sohaib")).unwrap();
        let h = insert(&db, &entry(&project, Tier::History, "decision", "keep memory in rally.db")).unwrap();

        materialize(&db, &root, &global).unwrap();
        materialize(&db, &root, &project).unwrap();
        let facts = fs::read_to_string(root.join("global/MEMORY.md")).unwrap();
        assert!(facts.contains("Sohaib"), "{facts}");
        let history_file = root.join(project.directory()).join(format!("history/{}.md", h.id));
        assert!(fs::read_to_string(&history_file).unwrap().contains("keep memory in rally.db"));
        // A sanitized project id keeps a hash so two ids cannot collide.
        assert!(project.directory().starts_with("projects/prj_a_b-"));

        // Deleting the tree loses nothing: rebuild reproduces it byte for byte.
        let before: Vec<(String, String)> = ["global/MEMORY.md".to_string(), format!("{}/MEMORY.md", project.directory()), format!("{}/history/{}.md", project.directory(), h.id)]
            .iter()
            .map(|p| (p.clone(), fs::read_to_string(root.join(p)).unwrap()))
            .collect();
        rebuild(&db, &root).unwrap();
        for (path, text) in before {
            assert_eq!(fs::read_to_string(root.join(&path)).unwrap(), text, "{path}");
        }

        // A removed entry disappears from the next materialization.
        remove(&db, &h.id).unwrap();
        materialize(&db, &root, &project).unwrap();
        assert!(!history_file.exists());
    }

    #[test]
    fn rebuild_refuses_a_directory_that_is_not_the_memory_root() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::memory().unwrap();
        assert!(rebuild(&db, dir.path()).is_err());
    }
}
