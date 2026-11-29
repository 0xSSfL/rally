//! `/api/rally/factory/snapshot`: the read-only factory floor, read on the machine that holds the database.
//!
//! The TUI's Factory tab shows the task worktrees a Lead created and which paths its agents claim. Both live in
//! rally's own `kv` table (`subagent-task:<root>:<task>`, `subagent-claim:<root>:<absolute path>`, written by
//! `rally-tools`' subagent tools), so the view can only be built where that table is — the connected server.
//!
//! This module reads **only those two prefixes**, walks them with bounded pages ([`Database::kv_scan_all`]) rather
//! than one unbounded `SELECT`, and projects each row onto the handful of fields the view renders. A row is never
//! forwarded wholesale: credentials, config, auth tokens and turn-offer material cannot reach the wire because they
//! are not in the projection, and any value carrying a suspicious marker is replaced before it is.

use rally_storage::Database;
use rally_server::rally_api::{FactoryClaimRow, FactorySnapshot, FactoryTaskRow};
use serde_json::Value;

use crate::engine::Engine;

/// Prefix of a task worktree record: `subagent-task:<root session>:<task slug>`.
pub const TASK_PREFIX: &str = "subagent-task:";
/// Prefix of a path claim: `subagent-claim:<root session>:<absolute path>`.
pub const CLAIM_PREFIX: &str = "subagent-claim:";

/// Per-query page size; `kv_scan` clamps it to 1..=1000.
const PAGE: usize = 200;
/// Most rows read per prefix. A floor with more than this is not a floor a human is reading; the cap keeps a
/// corrupted table from making a read-only request allocate without limit.
pub const MAX_ROWS: usize = 2_000;

/// The snapshot: this process's database, both prefixes, live claims only.
///
/// `kv_scan`/`kv_get` walk SQLite: keep them off the async runtime's workers, like the import and usage reads.
pub async fn read(engine: &Engine) -> Result<FactorySnapshot, String> {
    let db = engine.app.db.clone();
    tokio::task::spawn_blocking(move || snapshot(&db, rally_schema::id::now_ms()))
        .await
        .map_err(|e| format!("Could not read the factory floor: {e}"))?
        .map_err(|e| e.to_string())
}

/// The whole snapshot at `now` (epoch ms): every task record, and every claim that has not expired.
pub fn snapshot(db: &Database, now: u64) -> anyhow::Result<FactorySnapshot> {
    Ok(FactorySnapshot { tasks: tasks(db)?, claims: claims(db, now)? })
}

/// Every task worktree record under [`TASK_PREFIX`].
pub fn tasks(db: &Database) -> anyhow::Result<Vec<FactoryTaskRow>> {
    let mut rows = Vec::new();
    for (key, value) in db.kv_scan_all(TASK_PREFIX, PAGE, MAX_ROWS)? {
        let Some((root, slug)) = split_key(&key, TASK_PREFIX) else { continue };
        rows.push(task_row(key, root, slug, &value));
    }
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(rows)
}

/// Every claim under [`CLAIM_PREFIX`] still held at `now` (epoch ms).
///
/// An expired claim is never reported: the tools treat `expires <= now` as free, so showing it as held would be a
/// lie the view could not correct.
pub fn claims(db: &Database, now: u64) -> anyhow::Result<Vec<FactoryClaimRow>> {
    let mut rows = Vec::new();
    for (key, value) in db.kv_scan_all(CLAIM_PREFIX, PAGE, MAX_ROWS)? {
        let Some((root, path)) = split_key(&key, CLAIM_PREFIX) else { continue };
        let row = claim_row(key, root, path, &value);
        if row.expires > now {
            rows.push(row);
        }
    }
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(rows)
}

/// `prefix<root>:<rest>` → (`root`, `rest`). The root is a session id and never contains a colon; the rest is the
/// task slug or the absolute path, so it is taken whole (`splitn(3, ':')`) and may itself contain one.
fn split_key(key: &str, prefix: &str) -> Option<(String, String)> {
    let mut parts = key.strip_prefix(prefix)?.splitn(2, ':');
    let root = parts.next().filter(|r| !r.is_empty())?;
    let rest = parts.next().filter(|r| !r.is_empty())?;
    Some((root.to_string(), rest.to_string()))
}

/// One task record → the wire row. Only the four rendered fields are read; anything else in the record is ignored.
fn task_row(key: String, root: String, slug: String, value: &Value) -> FactoryTaskRow {
    FactoryTaskRow {
        key,
        root,
        slug,
        directory: text(value, "directory"),
        branch: text(value, "branch"),
        created: value.get("created").and_then(Value::as_i64).unwrap_or(0),
        created_by: text(value, "createdBy"),
    }
}

/// One claim record → the wire row (`expires` in epoch ms, as stored).
fn claim_row(key: String, root: String, path: String, value: &Value) -> FactoryClaimRow {
    FactoryClaimRow {
        key,
        root,
        path: redact(&path),
        owner: text(value, "owner"),
        session_id: text(value, "sessionID"),
        expires: value.get("expires").and_then(Value::as_u64).unwrap_or(0),
    }
}

/// A string field of `value`, redacted when it looks like material that must never leave the machine.
fn text(value: &Value, field: &str) -> String {
    redact(value.get(field).and_then(Value::as_str).unwrap_or_default())
}

/// Markers that mean "this is a secret", matched case-insensitively. A task slug or an owner name never contains
/// one; a directory that does is not a directory this endpoint should echo.
const SUSPICIOUS: &[&str] = &["token", "apikey", "api_key", "secret", "password", "credential", "bearer", "private_key"];

/// Replace `s` with a marker when it carries a suspicious word, so a field that somehow picked up a secret cannot
/// forward it. Ordinary paths and names pass through unchanged.
fn redact(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    if SUSPICIOUS.iter().any(|m| lower.contains(m)) {
        return "[redacted]".to_string();
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn db_with(rows: &[(&str, Value)]) -> Database {
        let db = Database::memory().unwrap();
        for (key, value) in rows {
            db.kv_set(key, value).unwrap();
        }
        db
    }

    #[test]
    fn a_task_record_maps_to_every_wire_field() {
        let db = db_with(&[
            (
                "subagent-task:ses_root:feature",
                json!({
                    "directory": "/w/feature", "branch": "feat/x-feature",
                    "created": 1_700_000_000_000i64, "createdBy": "ses_root",
                    "unrelated": {"token": "sk-nope"}
                }),
            ),
            ("subagent-task:ses_other:beta", json!({"directory": "/w/beta", "branch": "feat/beta"})),
        ]);
        let rows = tasks(&db).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            FactoryTaskRow {
                key: "subagent-task:ses_other:beta".into(),
                root: "ses_other".into(),
                slug: "beta".into(),
                directory: "/w/beta".into(),
                branch: "feat/beta".into(),
                created: 0,
                created_by: String::new(),
            }
        );
        let feature = rows.iter().find(|r| r.slug == "feature").unwrap();
        assert_eq!(feature.root, "ses_root");
        assert_eq!(feature.directory, "/w/feature");
        assert_eq!(feature.branch, "feat/x-feature");
        assert_eq!(feature.created, 1_700_000_000_000);
        assert_eq!(feature.created_by, "ses_root");
    }

    #[test]
    fn a_claim_record_maps_to_every_wire_field_and_expired_ones_are_dropped() {
        let db = db_with(&[
            ("subagent-claim:ses_root:/w/feature/src/lib.rs", json!({"owner": "build", "sessionID": "ses_child", "expires": 2_000u64})),
            ("subagent-claim:ses_root:/w/feature/src/old.rs", json!({"owner": "build", "sessionID": "ses_child", "expires": 500u64})),
        ]);
        let rows = claims(&db, 1_000).unwrap();
        assert_eq!(
            rows,
            vec![FactoryClaimRow {
                key: "subagent-claim:ses_root:/w/feature/src/lib.rs".into(),
                root: "ses_root".into(),
                path: "/w/feature/src/lib.rs".into(),
                owner: "build".into(),
                session_id: "ses_child".into(),
                expires: 2_000,
            }]
        );
        // Past its expiry the same claim is free, and the snapshot says so.
        assert!(claims(&db, 2_000).unwrap().is_empty());
    }

    #[test]
    fn only_the_two_prefixes_are_read() {
        let db = db_with(&[
            ("auth.token", json!({"access": "sk-live"})),
            ("subagent-task:ses_r:a", json!({"directory": "/w/a"})),
            ("subagent-claim:ses_r:/w/a", json!({"owner": "o", "sessionID": "s", "expires": 10})),
            ("subagent-notes:ses_r:x", json!({"directory": "/w/nope"})),
        ]);
        let snap = snapshot(&db, 5).unwrap();
        assert_eq!(snap.tasks.len(), 1);
        assert_eq!(snap.claims.len(), 1);
        let json = serde_json::to_string(&snap).unwrap();
        assert!(!json.contains("sk-live"), "{json}");
        assert!(!json.contains("nope"), "{json}");
    }

    #[test]
    fn a_path_that_looks_like_a_secret_is_redacted() {
        let db = db_with(&[(
            "subagent-claim:ses_r:/w/api_key.txt",
            json!({"owner": "build", "sessionID": "ses_c", "expires": 10}),
        )]);
        let rows = claims(&db, 5).unwrap();
        assert_eq!(rows[0].path, "[redacted]");
    }

    #[test]
    fn a_key_without_a_root_or_rest_is_skipped() {
        let db = db_with(&[
            ("subagent-task:", json!({"directory": "/w/none"})),
            ("subagent-task:ses_r", json!({"directory": "/w/none"})),
            ("subagent-task:ses_r:ok", json!({"directory": "/w/ok"})),
        ]);
        assert_eq!(tasks(&db).unwrap().len(), 1);
    }

    /// The TUI deserialises these keys; a rename on either side must fail here first.
    #[test]
    fn the_wire_shape_is_camel_case() {
        let snap = FactorySnapshot {
            tasks: vec![FactoryTaskRow {
                key: "subagent-task:ses_r:feature".into(),
                root: "ses_r".into(),
                slug: "feature".into(),
                directory: "/w/feature".into(),
                branch: "feat/feature".into(),
                created: 7,
                created_by: "ses_r".into(),
            }],
            claims: vec![FactoryClaimRow {
                key: "subagent-claim:ses_r:/w/feature".into(),
                root: "ses_r".into(),
                path: "/w/feature".into(),
                owner: "build".into(),
                session_id: "ses_c".into(),
                expires: 1_790_000_000_000,
            }],
        };
        assert_eq!(
            serde_json::to_value(&snap).unwrap(),
            json!({
                "tasks": [{
                    "key": "subagent-task:ses_r:feature", "root": "ses_r", "slug": "feature",
                    "directory": "/w/feature", "branch": "feat/feature", "created": 7, "createdBy": "ses_r"
                }],
                "claims": [{
                    "key": "subagent-claim:ses_r:/w/feature", "root": "ses_r", "path": "/w/feature",
                    "owner": "build", "sessionID": "ses_c", "expires": 1_790_000_000_000u64
                }]
            })
        );
    }
}
