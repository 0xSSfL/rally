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
use rally_server::rally_api::{
    FactoryBoardTaskRow, FactoryClaimRow, FactoryReviewFindingRow, FactoryReviewRow, FactorySnapshot, FactoryTaskRow,
    FactoryTeamBoardRow, FactoryTeamClaimRow, FactoryTeamMessageRow,
};
use std::collections::HashMap;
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
/// Delivery rows kept per generation. A generation's message budget is far smaller; the cap only
/// keeps a corrupted table from making the projection allocate without bound.
const MESSAGE_CAP: usize = 128;
/// Synthetic messages read per member session when looking for delivered team messages.
const MESSAGE_WINDOW: i64 = 256;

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
    Ok(FactorySnapshot {
        tasks: tasks(db)?,
        claims: claims(db, now)?,
        team_boards: team_boards(db, now)?,
    })
}

/// Every task worktree record under [`TASK_PREFIX`].
pub fn tasks(db: &Database) -> anyhow::Result<Vec<FactoryTaskRow>> {
    let mut rows = Vec::new();
    let boards = active_team_tasks(db)?;
    for (key, value) in db.kv_scan_all(TASK_PREFIX, PAGE, MAX_ROWS)? {
        let Some((root, slug)) = split_key(&key, TASK_PREFIX) else { continue };
        let mut row = task_row(key, root.clone(), slug, &value);
        row.team_tasks = boards.get(&root).cloned().unwrap_or_default();
        rows.push(row);
    }
    rows.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(rows)
}

const TEAM_TASK_PREFIX: &str = "team:";

/// Read only generation-scoped board rows and project an explicit allowlist of fields.
fn team_task_rows(db: &Database) -> anyhow::Result<HashMap<(String, String), Vec<FactoryBoardTaskRow>>> {
    let mut boards: HashMap<(String, String), Vec<FactoryBoardTaskRow>> = HashMap::new();
    for (key, value) in db.kv_scan_all(TEAM_TASK_PREFIX, PAGE, MAX_ROWS)? {
        let Some((root, suffix)) = split_key(&key, TEAM_TASK_PREFIX) else { continue };
        let Some(task_id) = suffix.strip_prefix("task:").and_then(|id| id.parse::<u64>().ok()) else { continue };
        let Some(generation_id) = value.get("generationID").and_then(Value::as_str) else { continue };
        let review = value.get("review").and_then(project_review);
        let row = FactoryBoardTaskRow {
            id: task_id,
            title: redacted_value(&value, "title"),
            status: redacted_value(&value, "status"),
            owner: optional_redacted(&value, "owner"),
            owner_session_id: optional_redacted(&value, "ownerSession"),
            depends_on: value.get("dependsOn").and_then(Value::as_array).into_iter().flatten()
                .filter_map(Value::as_u64).take(256).collect(),
            write_scopes: value.get("writeScopes").and_then(Value::as_array).into_iter().flatten()
                .filter_map(Value::as_str).take(256).map(redact).collect(),
            revision: value.get("revision").and_then(Value::as_u64).unwrap_or(0),
            review,
        };
        boards.entry((root, generation_id.to_string())).or_default().push(row);
    }
    for rows in boards.values_mut() {
        rows.sort_by_key(|row| row.id);
    }
    Ok(boards)
}

/// Compatibility projection for worktree task cards: attach only the currently active generation.
fn active_team_tasks(db: &Database) -> anyhow::Result<HashMap<String, Vec<FactoryBoardTaskRow>>> {
    let mut active = HashMap::new();
    for (key, value) in db.kv_scan_all("team-active:", PAGE, MAX_ROWS)? {
        let Some(root) = key.strip_prefix("team-active:").filter(|root| !root.is_empty()) else { continue };
        let generation_id = value.as_str().map(str::to_string);
        if let Some(generation_id) = generation_id {
            active.insert(root.to_string(), generation_id);
        }
    }
    let by_generation = team_task_rows(db)?;
    let now = rally_schema::id::now_ms();
    let mut out = HashMap::new();
    for (root, generation) in active {
        let mut rows = by_generation.get(&(root.clone(), generation.clone())).cloned().unwrap_or_default();
        // HO-29: the active generation's budget rides with its worktree task card too.
        if let Some(value) = db.kv_get(&format!("team-generation:{root}:{generation}"))?
            && let Some(budget) = budget_task_row(db, &value, now)?
        {
            rows.push(budget);
        }
        if !rows.is_empty() {
            out.insert(root, rows);
        }
    }
    Ok(out)
}

/// All generations, including closed history and roots without worktree task rows.
pub fn team_boards(db: &Database, now: u64) -> anyhow::Result<Vec<FactoryTeamBoardRow>> {
    // Status for the board, member sessions for the delivery projection (a retired member keeps
    // its history in the generation state).
    let mut generations: HashMap<(String, String), (String, Option<FactoryBoardTaskRow>, Vec<String>)> = HashMap::new();
    for (key, value) in db.kv_scan_all("team-generation:", PAGE, MAX_ROWS)? {
        let Some((root, generation_id)) = split_key(&key, "team-generation:") else { continue };
        let status = value.get("status").and_then(Value::as_str).unwrap_or_default().to_string();
        let budget = budget_task_row(db, &value, now)?;
        let members = value
            .get("members")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|member| member.get("session_id").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        generations.insert((root, generation_id), (status, budget, members));
    }
    let mut messages = team_message_rows(db, &generations)?;
    let mut tasks = team_task_rows(db)?;
    let mut claims: HashMap<(String, String), Vec<FactoryTeamClaimRow>> = HashMap::new();
    for (key, value) in db.kv_scan_all("team-claim:", PAGE, MAX_ROWS)? {
        let Some((root, suffix)) = split_key(&key, "team-claim:") else { continue };
        let Some((generation_id, _encoded_path)) = suffix.split_once(':') else { continue };
        let expires = value.get("expires").and_then(Value::as_u64).unwrap_or(0);
        if expires <= now {
            continue;
        }
        let Some(path) = value.get("path").and_then(Value::as_str) else { continue };
        let claim = FactoryTeamClaimRow {
            path: redact(path),
            owner: optional_redacted(&value, "owner").unwrap_or_default(),
            session_id: optional_redacted(&value, "sessionID").unwrap_or_default(),
            expires,
            task_id: value.get("taskID").and_then(Value::as_u64),
        };
        claims.entry((root, generation_id.to_string())).or_default().push(claim);
    }
    let mut rows = Vec::with_capacity(generations.len());
    for ((root, generation_id), (status, budget, _members)) in generations {
        let revision = db.kv_get(&format!("team-board-revision:{root}"))?
            .and_then(|value| value.as_u64()).unwrap_or(0);
        let mut generation_claims = claims.remove(&(root.clone(), generation_id.clone())).unwrap_or_default();
        generation_claims.sort_by(|a, b| a.path.cmp(&b.path));
        let mut generation_tasks = tasks.remove(&(root.clone(), generation_id.clone())).unwrap_or_default();
        // HO-29: the generation's effort budget as a read-only row. It is a display row only; no
        // live state is written for it (the board itself is a projection).
        if let Some(budget) = budget {
            generation_tasks.push(budget);
        }
        rows.push(FactoryTeamBoardRow {
            root_session_id: root.clone(),
            generation_id: generation_id.clone(),
            status,
            revision,
            tasks: generation_tasks,
            claims: generation_claims,
            messages: messages.remove(&(root, generation_id)).unwrap_or_default(),
        });
    }
    rows.sort_by(|a, b| a.root_session_id.cmp(&b.root_session_id).then(a.generation_id.cmp(&b.generation_id)));
    Ok(rows)
}

/// The HO-29 budget row of one `team-generation:` value, when it has a budget. Read-only: used
/// and limit come from the stored generation state and its members' session totals; nothing is
/// written. It is a presentation row (id `u64::MAX`), never a real task.
fn budget_task_row(db: &Database, value: &Value, now: u64) -> anyhow::Result<Option<FactoryBoardTaskRow>> {
    let board = db
        .with(|c| Ok::<_, rusqlite::Error>(rally_core::team::budget_board(c, value, now)))?
        .map(|board| FactoryBoardTaskRow {
            id: u64::MAX,
            title: "Team budget".into(),
            // Numbers and fixed words only: nothing here can carry a session value, so the
            // module's secret-marker redaction would only hide the word "tokens" itself.
            status: board.summary(),
            owner: None,
            owner_session_id: None,
            depends_on: Vec::new(),
            write_scopes: Vec::new(),
            revision: 0,
            review: None,
        });
    Ok(board)
}

/// Delivery evidence for directed team messages, scoped to `(root, generation)`.
///
/// Only durable rows are used: a pending `session_inbox` row (its state is the stored delivery
/// mode) and a delivered `session_message` that kept the trusted `metadata.teamMessage` envelope.
/// A cancelled message leaves neither, so it is absent rather than being inferred as delivered.
fn team_message_rows(
    db: &Database,
    generations: &HashMap<(String, String), (String, Option<FactoryBoardTaskRow>, Vec<String>)>,
) -> anyhow::Result<HashMap<(String, String), Vec<FactoryTeamMessageRow>>> {
    // One entry per message id: a delivered message replaces its earlier pending row.
    let mut found: HashMap<String, (String, String, FactoryTeamMessageRow)> = HashMap::new();
    db.with(|c| {
        let mut inbox = c.prepare(
            "SELECT id, payload, delivery, time_created FROM session_inbox ORDER BY enqueued_seq DESC LIMIT ?1",
        )?;
        let rows = inbox.query_map([MAX_ROWS as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?))
        })?;
        for row in rows {
            let (id, payload, delivery, created) = row?;
            let Ok(payload) = serde_json::from_str::<Value>(&payload) else { continue };
            let Some(metadata) = payload.get("metadata") else { continue };
            let Some((root, generation, sender, target)) = team_envelope(metadata) else { continue };
            found.insert(
                id.clone(),
                (
                    root,
                    generation,
                    FactoryTeamMessageRow {
                        id,
                        sender_session_id: sender,
                        target_session_id: target,
                        state: if delivery == "queue" { "queued" } else { "steered" }.into(),
                        created,
                    },
                ),
            );
        }
        let mut messages = c.prepare(
            "SELECT id, data, time_created FROM session_message WHERE session_id = ?1 AND type = 'synthetic' \
             ORDER BY seq DESC LIMIT ?2",
        )?;
        for ((root, generation), (status, _budget, sessions)) in generations {
            // Delivered history is only valuable for the open generation the floor renders.
            if status != "open" {
                continue;
            }
            for session in sessions {
                let rows = messages.query_map(rusqlite::params![session, MESSAGE_WINDOW], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                })?;
                for row in rows {
                    let (id, data, created) = row?;
                    let Ok(data) = serde_json::from_str::<Value>(&data) else { continue };
                    let Some(metadata) = data.get("metadata") else { continue };
                    let Some((message_root, message_generation, sender, target)) = team_envelope(metadata) else { continue };
                    if &message_root != root || &message_generation != generation {
                        continue;
                    }
                    found.insert(
                        id.clone(),
                        (
                            root.to_string(),
                            generation.to_string(),
                            FactoryTeamMessageRow {
                                id,
                                sender_session_id: sender,
                                target_session_id: target,
                                state: "delivered".into(),
                                created,
                            },
                        ),
                    );
                }
            }
        }
        Ok(())
    })?;
    let mut out: HashMap<(String, String), Vec<FactoryTeamMessageRow>> = HashMap::new();
    for (_, (root, generation, row)) in found {
        out.entry((root, generation)).or_default().push(row);
    }
    for rows in out.values_mut() {
        rows.sort_by(|a, b| b.created.cmp(&a.created).then(a.id.cmp(&b.id)));
        rows.truncate(MESSAGE_CAP);
    }
    Ok(out)
}

/// The trusted team envelope `(root, generation, sender, target)` from a metadata object. Every
/// field is required: a partial envelope is never attributed to a member.
fn team_envelope(metadata: &Value) -> Option<(String, String, String, String)> {
    let message = metadata.get("teamMessage")?;
    let field = |name: &str| {
        message
            .get(name)
            .and_then(Value::as_str)
            .map(|value| redact(value).chars().take(128).collect::<String>())
    };
    Some((field("rootSessionID")?, field("generationID")?, field("senderSessionID")?, field("targetSessionID")?))}

fn project_review(value: &Value) -> Option<FactoryReviewRow> {
    Some(FactoryReviewRow {
        status: value.get("status").and_then(Value::as_str).map(redact).unwrap_or_default(),
        findings: value.get("findings").and_then(Value::as_array).into_iter().flatten().take(128).map(|finding| {
            FactoryReviewFindingRow {
                id: finding.get("id").and_then(Value::as_str).map(redact).unwrap_or_default(),
                severity: finding.get("severity").and_then(Value::as_str).map(redact).unwrap_or_default(),
                status: finding.get("status").and_then(Value::as_str).map(redact).unwrap_or_default(),
                path: finding.get("path").and_then(Value::as_str).map(redact),
                line: finding.get("line").and_then(Value::as_u64),
                summary: finding.get("summary").and_then(Value::as_str).map(redact).unwrap_or_default(),
                reviewer_session_id: finding.get("reviewerSessionID").and_then(Value::as_str).map(redact),
            }
        }).collect(),
    })
}

fn redacted_value(value: &Value, field: &str) -> String {
    value.get(field).and_then(Value::as_str).map(redact).unwrap_or_default()
}

fn optional_redacted(value: &Value, field: &str) -> Option<String> {
    value.get(field).and_then(Value::as_str).map(redact)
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
        team_tasks: Vec::new(),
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
                team_tasks: Vec::new(),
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
    fn only_explicit_factory_prefixes_are_projected() {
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
    fn factory_snapshot_attaches_sanitized_team_rows_without_inventing_review_verdicts() {
        let db = db_with(&[
            ("subagent-task:ses_root:implementation", json!({"directory": "/w/implementation", "branch": "feat/work"})),
            ("team-generation:ses_root:gen_fixture", json!({"status":"open"})),
            ("team-active:ses_root", json!("gen_fixture")),
            (
                "team:ses_root:task:4",
                json!({
                    "id": 4,
                    "generationID": "gen_fixture",
                    "title": "Implement parser",
                    "status": "in_progress",
                    "owner": "worker",
                    "ownerSession": "ses_worker",
                    "dependsOn": [2],
                    "writeScopes": ["src/parser.rs"],
                    "revision": 7,
                    "review": {
                        "status": "changes_requested",
                        "findings": [{
                            "id": "finding-1",
                            "severity": "high",
                            "status": "open",
                            "path": "src/parser.rs",
                            "line": 12,
                            "summary": "Reject malformed token input",
                            "reviewerSessionID": "ses_reviewer"
                        }]
                    },
                    "unrelated": {"accessToken": "sk-live"}
                }),
            ),
        ]);
        let snapshot = snapshot(&db, 0).unwrap();
        let task = &snapshot.tasks[0];
        assert_eq!(task.team_tasks.len(), 1);
        let row = &task.team_tasks[0];
        assert_eq!(row.id, 4);
        assert_eq!(row.owner_session_id.as_deref(), Some("ses_worker"));
        assert_eq!(row.depends_on, vec![2]);
        assert_eq!(row.review.as_ref().unwrap().status, "changes_requested");
        assert_eq!(row.review.as_ref().unwrap().findings[0].line, Some(12));
        let wire = serde_json::to_string(&snapshot).unwrap();
        assert!(!wire.contains("sk-live"), "{wire}");
        assert!(!wire.contains("\"passed\""), "empty or absent findings are never upgraded to pass: {wire}");
    }

    #[test]
    fn generation_projection_includes_roots_without_worktrees_and_scopes_claims() {
        let db = db_with(&[
            ("team-generation:ses_root:gen_new", json!({"status": "open"})),
            ("team-generation:ses_root:gen_old", json!({"status": "closed"})),
            ("team-active:ses_root", json!("gen_new")),
            ("team-board-revision:ses_root", json!(12)),
            ("team:ses_root:task:4", json!({"id":4,"generationID":"gen_new","title":"Current","status":"pending","writeScopes":["src/"]})),
            ("team:ses_root:task:5", json!({"id":5,"generationID":"gen_old","title":"Historical","status":"complete"})),
            (
                "team-claim:ses_root:gen_new:2f772f737263",
                json!({"path":"/w/src","owner":"worker","sessionID":"ses_worker","taskID":4,"expires":2000}),
            ),
            (
                "team-claim:ses_root:gen_old:2f772f6f6c64",
                json!({"path":"/w/old","owner":"worker","sessionID":"ses_old_worker","expires":2000}),
            ),
            (
                "team-claim:ses_root:gen_new:expired",
                json!({"path":"/w/expired","owner":"worker","sessionID":"ses_worker","expires":1000}),
            ),
        ]);

        let snap = snapshot(&db, 1000).unwrap();
        assert!(snap.tasks.is_empty(), "a generation must not depend on a worktree row");
        assert_eq!(snap.team_boards.len(), 2);

        let current = snap.team_boards.iter().find(|board| board.generation_id == "gen_new").unwrap();
        assert_eq!(current.root_session_id, "ses_root");
        assert_eq!(current.status, "open");
        assert_eq!(current.revision, 12);
        assert_eq!(current.tasks.iter().map(|task| task.id).collect::<Vec<_>>(), vec![4]);
        assert_eq!(current.claims.len(), 1);
        assert_eq!(current.claims[0].task_id, Some(4));
        assert_eq!(current.claims[0].session_id, "ses_worker");

        let historical = snap.team_boards.iter().find(|board| board.generation_id == "gen_old").unwrap();
        assert_eq!(historical.status, "closed");
        assert_eq!(historical.tasks.iter().map(|task| task.id).collect::<Vec<_>>(), vec![5]);
        assert_eq!(historical.claims.len(), 1);
    }

    /// HO-29: a generation budget is projected as one read-only row with used/limit, and nothing
    /// is written back.
    #[test]
    fn a_generation_budget_is_projected_read_only() {
        let db = db_with(&[(
            "team-generation:ses_root:team_1",
            json!({
                "root": "ses_root", "id": "team_1", "lead": "ses_root", "status": "open",
                "messages_max": 64, "wakeups_max": 16, "messages_used": 0, "wakeups_used": 0,
                "members": [{"session_id": "ses_root", "role": "lead", "active": true,
                             "baseline_tokens": 0, "baseline_cost": 0.0}],
                "budget": {"enabled": true, "max_tokens": 1000, "max_cost": 2.0,
                           "max_wall_seconds": 60, "created": 0}
            }),
        )]);
        db.with(|c| {
            c.execute_batch("INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global','/',0,0,'[]');")?;
            c.execute(
                "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated, cost, tokens_input) \
                 VALUES ('ses_root','global','s','/w','v',0,0,0.5,100)",
                [],
            )
        })
        .unwrap();
        let boards = team_boards(&db, 30_000).unwrap();
        let row = boards[0].tasks.iter().find(|task| task.title == "Team budget").unwrap();
        assert_eq!(row.id, u64::MAX);
        assert!(row.status.contains("tokens 100/1000"), "{}", row.status);
        assert!(row.status.contains("cost $0.50/$2.00"), "{}", row.status);
        assert!(row.status.contains("wall 30s/60s"), "{}", row.status);
        // Read-only: the stored generation is unchanged.
        assert_eq!(db.kv_get("team-generation:ses_root:team_1").unwrap().unwrap()["status"], "open");
    }

    #[test]
    fn team_message_projection_reports_pending_and_delivered_without_inventing_success() {
        let db = Database::memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT OR IGNORE INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global', '/', 0, 0, '[]');
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES
                 ('ses_root', 'global', 'lead', '/w', 'v', 1, 1),
                 ('ses_worker', 'global', 'worker', '/w/wt/task', 'v', 1, 1);",
            )?;
            // Still in the recipient's inbox: the stored delivery mode is the state.
            c.execute(
                "INSERT INTO session_inbox (id, session_id, type, payload, delivery, enqueued_seq, time_created) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    "msg_pending",
                    "ses_worker",
                    "synthetic",
                    json!({"text":"question","metadata":{"teamMessage":{"rootSessionID":"ses_root","generationID":"gen","senderSessionID":"ses_root","targetSessionID":"ses_worker"}}}).to_string(),
                    "queue",
                    1i64,
                    10i64
                ],
            )?;
            // Delivered: the inbox row is consumed and the transcript keeps the envelope.
            c.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    "msg_delivered",
                    "ses_worker",
                    "synthetic",
                    1i64,
                    20i64,
                    20i64,
                    json!({"id":"msg_delivered","type":"synthetic","metadata":{"teamMessage":{"rootSessionID":"ses_root","generationID":"gen","senderSessionID":"ses_root","targetSessionID":"ses_worker"}}}).to_string()
                ],
            )?;
            // A secret-shaped envelope is redacted, never forwarded.
            c.execute(
                "INSERT INTO session_inbox (id, session_id, type, payload, delivery, enqueued_seq, time_created) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    "msg_secret",
                    "ses_worker",
                    "synthetic",
                    json!({"metadata":{"teamMessage":{"rootSessionID":"ses_root","generationID":"gen","senderSessionID":"sk-live-api_key","targetSessionID":"ses_worker"}}}).to_string(),
                    "steer",
                    2i64,
                    30i64
                ],
            )?;
            Ok(())
        })
        .unwrap();
        db.kv_set(
            "team-generation:ses_root:gen",
            &json!({"status":"open","members":[
                {"session_id":"ses_root","role":"lead","active":true},
                {"session_id":"ses_worker","role":"worker","active":true}
            ]}),
        )
        .unwrap();

        let snap = snapshot(&db, 0).unwrap();
        let board = &snap.team_boards[0];
        assert_eq!(board.messages.len(), 3);
        let state = |id: &str| board.messages.iter().find(|message| message.id == id).map(|message| message.state.as_str());
        assert_eq!(state("msg_pending"), Some("queued"));
        assert_eq!(state("msg_delivered"), Some("delivered"));
        assert_eq!(state("msg_secret"), Some("steered"));
        assert_eq!(board.messages.iter().find(|m| m.id == "msg_secret").unwrap().sender_session_id, "[redacted]");
        // Newest evidence first.
        assert_eq!(board.messages[0].id, "msg_secret");
        // No row means no claim: an unknown message is simply absent.
        assert!(!board.messages.iter().any(|message| message.id == "msg_never_sent"));
        let wire = serde_json::to_string(&snap).unwrap();
        assert!(!wire.contains("sk-live"), "{wire}");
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
                team_tasks: Vec::new(),
            }],
            claims: vec![FactoryClaimRow {
                key: "subagent-claim:ses_r:/w/feature".into(),
                root: "ses_r".into(),
                path: "/w/feature".into(),
                owner: "build".into(),
                session_id: "ses_c".into(),
                expires: 1_790_000_000_000,
            }],
            team_boards: vec![],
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
