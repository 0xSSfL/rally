//! Session history reads (`core/session/history.ts`): the messages since the latest compaction that bounds a
//! read, with a summary's kept text rebuilt from `metadata.keepID`.

use rally_schema::message::{AssistantContent, CompactionStatus, Created, ToolState};
use rally_schema::types::ModelRef;
use rally_schema::Message;
use rally_storage::Database;
use rusqlite::types::Value as Sql;
use rusqlite::{params_from_iter, OptionalExtension};
use serde_json::Value;

/// Which completed compactions bound a history read. Local summaries always do. Native windows do for
/// model-neutral readers (`Latest`), never for the original transcript (`Local`), and only when the target
/// model can replay them.
#[derive(Debug, Clone, Copy)]
pub enum Boundary<'a> {
    Latest,
    Local,
    Model(&'a ModelRef),
}

/// `isNativeCompaction`: a completed provider compaction, which replays `native.messages` instead of a summary.
pub fn is_native_compaction(message: &Message) -> bool {
    matches!(
        message,
        Message::Compaction(c) if matches!(&c.status, CompactionStatus::Completed { native: Some(n), .. } if n.contains_key("messages"))
    )
}

/// The window of a native compaction (`native.messages`).
pub fn native_window(message: &Message) -> Option<&Value> {
    match message {
        Message::Compaction(c) => match &c.status {
            CompactionStatus::Completed { native: Some(n), .. } => n.get("messages"),
            _ => None,
        },
        _ => None,
    }
}

/// `NativeWindow`: a native compaction's window, canonical AI messages stored as JSON. Decoding is protocol
/// neutral: a Responses developer echo is dropped later, when the Responses lowering replays the window.
pub fn decode_window(messages: &Value) -> Option<Vec<rally_ai::types::Message>> {
    serde_json::from_value(messages.clone()).ok()
}

/// Like other native data, a window only replays on the model that made it. One that no longer decodes, for
/// example a malformed one from a compaction hook, is skipped the same way instead of failing the session.
fn replayable(message: &Message, boundary: Boundary) -> bool {
    if !is_native_compaction(message) {
        return true;
    }
    match boundary {
        Boundary::Latest => true,
        Boundary::Local => false,
        Boundary::Model(target) => {
            let Message::Compaction(c) = message else { return false };
            let CompactionStatus::Completed { model, .. } = &c.status else { return false };
            model.as_ref().is_some_and(|m| m.provider_id == target.provider_id && m.id == target.id)
                && native_window(message).and_then(decode_window).is_some()
        }
    }
}

/// `latestCompaction`: the sequence of the newest completed compaction (before `before`) that bounds the read.
fn latest_compaction(db: &Database, session: &str, boundary: Boundary, before: Option<i64>) -> anyhow::Result<Option<i64>> {
    let mut sql = "SELECT seq FROM session_message WHERE session_id = ? AND type = 'compaction' AND json_extract(data, '$.status') = 'completed'".to_string();
    let mut args: Vec<Sql> = vec![Sql::Text(session.into())];
    if let Some(before) = before {
        sql.push_str(" AND seq < ?");
        args.push(Sql::Integer(before));
    }
    // Rows written before v2.1 hold the window in `providerContext`.
    let local = "coalesce(json_extract(data, '$.native.messages'), json_extract(data, '$.providerContext')) IS NULL";
    match boundary {
        Boundary::Latest => {}
        Boundary::Local => sql.push_str(&format!(" AND {local}")),
        Boundary::Model(m) => {
            sql.push_str(&format!(
                " AND ({local} OR (json_extract(data, '$.model.providerID') = ? AND json_extract(data, '$.model.id') = ?))"
            ));
            args.push(Sql::Text(m.provider_id.clone()));
            args.push(Sql::Text(m.id.clone()));
        }
    }
    sql.push_str(" ORDER BY seq DESC LIMIT 1");
    Ok(db.with(|c| c.query_row(&sql, params_from_iter(args.iter()), |r| r.get(0)).optional())?)
}

/// Decoded rows `(seq, message)` of a session from `from` (inclusive) to `to` (exclusive), in sequence order.
/// Every row decodes through [`Message::from_row`], which upgrades rows written in older shapes.
fn rows(db: &Database, session: &str, from: Option<i64>, to: Option<i64>) -> anyhow::Result<Vec<(i64, Message)>> {
    let rows: Vec<(i64, String, String, String)> = db.with(|c| {
        let mut s = c.prepare(
            "SELECT seq, id, type, data FROM session_message WHERE session_id = ?1 AND seq >= ?2 AND seq < ?3 ORDER BY seq ASC",
        )?;
        let mut rows: Vec<(i64, String, String, String)> = s
            .query_map(rusqlite::params![session, from.unwrap_or(i64::MIN), to.unwrap_or(i64::MAX)], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        // `decodeMessageRows`: parts a newer release moved to `session_part`, then media from `blob`.
        rally_storage::stored::restore(c, &mut rows)?;
        Ok(rows)
    })?;
    Ok(decode_rows(rows))
}

/// Decode stored rows, dropping (with a warning) the ones that fail.
fn decode_rows(rows: Vec<(i64, String, String, String)>) -> Vec<(i64, Message)> {
    rows.into_iter()
        .filter_map(|(seq, id, kind, data)| match Message::from_row(&id, &kind, &data) {
            Ok(m) => Some((seq, m)),
            Err(e) => {
                tracing::warn!(id, kind, error = %e, "failed to decode session message");
                None
            }
        })
        .collect()
}

/// `messageEntries`
pub fn entries(db: &Database, session: &str, boundary: Boundary) -> anyhow::Result<Vec<(i64, Message)>> {
    entries_before(db, session, boundary, None)
}

fn entries_before(db: &Database, session: &str, boundary: Boundary, before: Option<i64>) -> anyhow::Result<Vec<(i64, Message)>> {
    let compaction = latest_compaction(db, session, boundary, before)?;
    let decoded = rows(db, session, compaction, None)?;
    // A window that cannot replay leaves nothing to start from, so read from the compaction before it.
    if let (Some(seq), Some((_, start))) = (compaction, decoded.first())
        && !replayable(start, boundary)
    {
        return entries_before(db, session, boundary, Some(seq));
    }
    let entries = if compaction.is_some() { with_recent_text(db, session, decoded)? } else { decoded };
    // Re-expansion may cross a native checkpoint whose completion already advanced the instruction epoch: the
    // baseline supersedes the chronological updates before it. Forks seed their baseline at sequence 0 but
    // retain parent sequences, so the copied checkpoint still retires them.
    let native = entries.iter().rev().find(|(_, m)| is_native_compaction(m)).map(|(seq, _)| *seq);
    // The instruction baseline covers every update before its epoch. A committed revert that removes an update
    // clears the state, so the next baseline is rendered fresh and covers every surviving update (2.3.0, #63667).
    let epoch = crate::instruction_state::epoch_start(db, session)?.unwrap_or(i64::MAX);
    let stale_update = |seq: i64, m: &Message| {
        matches!(m, Message::System { metadata: Some(metadata), .. } if metadata.get("notice").and_then(Value::as_str) == Some("instructions"))
            && seq < epoch
    };
    // Skipped native checkpoints are not textual summaries. Their original transcript remains available.
    Ok(entries
        .into_iter()
        .filter(|(seq, m)| {
            !(matches!(m, Message::System { .. }) && native.is_some_and(|n| *seq < n)) && !stale_update(*seq, m) && replayable(m, boundary)
        })
        .collect())
}

/// `withRecentText`: a summary compaction references its kept messages by `metadata.keepID` instead of storing
/// them, so history rebuilds their text from the messages between that one and the compaction, in memory only
/// (see [`crate::recent_text::kept`]). Compactions written before the reference have none and keep the text
/// they stored.
fn with_recent_text(db: &Database, session: &str, mut entries: Vec<(i64, Message)>) -> anyhow::Result<Vec<(i64, Message)>> {
    let Some((first_seq, Message::Compaction(compaction))) = entries.first() else { return Ok(entries) };
    if !matches!(compaction.status, CompactionStatus::Completed { .. }) {
        return Ok(entries);
    }
    let Some(keep) = compaction.metadata.as_ref().and_then(|m| m.get("keepID")).and_then(Value::as_str) else {
        return Ok(entries);
    };
    // `Schema.is(SessionMessage.ID)`: anything else is not a message reference.
    if !keep.starts_with("msg_") {
        return Ok(entries);
    }
    let start: Option<i64> = db.with(|c| {
        c.query_row("SELECT seq FROM session_message WHERE session_id = ? AND id = ?", [session, keep], |r| r.get(0))
            .optional()
    })?;
    let Some(start) = start else { return Ok(entries) };
    let first_seq = *first_seq;
    let recent = rows(db, session, Some(start), Some(first_seq))?
        .iter()
        .map(|(_, m)| crate::recent_text::message_to_text(m))
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if let Some((_, Message::Compaction(c))) = entries.first_mut() {
        c.metadata.get_or_insert_with(Default::default).insert("recent".into(), Value::String(recent));
    }
    Ok(entries)
}

/// `SessionHistory.load`
///
/// Phase A′: a session may carry `metadata.seed = { from, seq }`, which names a **prefix** of another
/// session rather than copying it. The prefix is prepended here, so a seeded child holds no second
/// copy of the parent's turns in its own message store — the duplication A introduced by inlining a
/// transcript into the first message is gone, and compaction only ever sees messages the child
/// produced itself.
pub fn load(db: &Database, session: &str, boundary: Boundary) -> anyhow::Result<Vec<Message>> {
    let own = entries(db, session, boundary)?;
    // Once the child has compacted, its summary already covers the seeded prefix, so prepending the
    // raw turns again would duplicate them. A compaction at the head of the child's own history
    // retires the prefix, exactly as a copied checkpoint retires a fork's inherited sequences.
    let compacted = matches!(own.first(), Some((_, Message::Compaction(_))));
    let mut messages = if compacted { Vec::new() } else { prefix(db, session, boundary)? };
    messages.extend(own.into_iter().map(|(_, m)| m));
    Ok(messages)
}

/// The seeded prefix for `session`, if it carries one: the parent's turns up to and including `seq`,
/// the last sequence that existed when the child was spawned.
///
/// A seed that cannot be read — no parent, a truncated parent, a parent that was pruned — yields no
/// prefix rather than an error. A child that loses its prefix is a child with a shorter context, which
/// is the same failure as a fork whose parent history was compacted away; failing the turn would be
/// worse, because the child can still do its work from its own brief.
pub fn prefix(db: &Database, session: &str, boundary: Boundary) -> anyhow::Result<Vec<Message>> {
    let Some(seed) = seed_of(db, session)? else { return Ok(Vec::new()) };
    let Ok(entries) = entries(db, &seed.from, boundary) else { return Ok(Vec::new()) };
    Ok(entries
        .into_iter()
        .take_while(|(seq, _)| (*seq as u64) <= seed.seq)
        .map(|(_, m)| m)
        .collect())
}

/// `metadata.seed`, when it names another session. A self-seed is refused: it would make `load`
/// recursive without ever terminating.
fn seed_of(db: &Database, session: &str) -> anyhow::Result<Option<Seed>> {
    let Some(info) = db.session_get(session)? else { return Ok(None) };
    let Some(metadata) = info.metadata else { return Ok(None) };
    let Some(seed) = metadata.get("seed") else { return Ok(None) };
    let from = seed.get("from").and_then(Value::as_str).unwrap_or_default();
    let seq = seed.get("seq").and_then(Value::as_u64).unwrap_or(0);
    if from.is_empty() || from == session || seq == 0 {
        return Ok(None);
    }
    Ok(Some(Seed { from: from.to_string(), seq }))
}

/// A seeded prefix: `from` up to (excluding) `seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seed {
    pub from: String,
    pub seq: u64,
}

// ---------------------------------------------------------------------------------------------
// HO-16: the post-compaction reload contract
// ---------------------------------------------------------------------------------------------

/// Code points the re-attached skill bodies may use; HO-26 tunes the per-skill policy.
pub const SKILL_REATTACH_BUDGET: usize = 8_000;
/// Code points the recent-file note may use.
pub const FILE_REATTACH_BUDGET: usize = 1_000;
/// At most this many recent file paths are listed.
pub const FILE_REATTACH_LIMIT: usize = 5;
/// Stored rows the reload reads before the checkpoint, newest first: a bound on a long session.
pub const RELOAD_SCAN: i64 = 256;

/// What happens to one kind of context item after a compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reload {
    /// Disk-backed: the next request rebuilds it from the source of truth.
    Reload,
    /// Kept beside the checkpoint, newest first, within a budget in code points.
    Reattach { budget: usize },
    /// The checkpoint summary is the only copy.
    Summarize,
    /// Deliberately left out of the model-visible view; the rows stay in rally.db.
    Drop,
}

/// One row of the reload table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReloadItem {
    pub item: &'static str,
    pub action: Reload,
    pub why: &'static str,
}

/// The post-compaction reload contract, item by item (HO-16 / H-CX5). The model-visible view
/// may shrink; nothing here deletes a row from rally.db.
pub const RELOAD_TABLE: &[ReloadItem] = &[
    ReloadItem {
        item: "baseline instructions (global and project AGENTS.md)",
        action: Reload::Reload,
        why: "recomputed into the system prompt on every request",
    },
    ReloadItem {
        item: "path-scoped rules",
        action: Reload::Reload,
        why: "the next read of a path injects them again",
    },
    ReloadItem { item: "git status snapshot", action: Reload::Reload, why: "captured at each step" },
    ReloadItem {
        item: "most recent invocation of each skill",
        action: Reload::Reattach { budget: SKILL_REATTACH_BUDGET },
        why: "the newest body per skill, whole, newest first",
    },
    ReloadItem {
        item: "durable handoff artifact",
        action: Reload::Reattach { budget: HANDOFF_BUDGET },
        why: "the checkpoint's structured state, bounded; re-read after compaction and on resume",
    },
    ReloadItem {
        item: "recent user messages",
        action: Reload::Reattach { budget: crate::compaction::CHECKPOINT_USER_BUDGET },
        why: "stored verbatim inside the checkpoint",
    },
    ReloadItem {
        item: "recent files read or edited",
        action: Reload::Reattach { budget: FILE_REATTACH_BUDGET },
        why: "the five most recent paths are listed, not their contents",
    },
    ReloadItem {
        item: "conversation checkpoint",
        action: Reload::Summarize,
        why: "the structured summary is the record of everything else",
    },
    ReloadItem {
        item: "old tool outputs",
        action: Reload::Drop,
        why: "the rows stay in rally.db; the summary carries what mattered",
    },
    ReloadItem { item: "reasoning", action: Reload::Drop, why: "provider-private and superseded by later turns" },
    ReloadItem {
        item: "superseded instruction updates",
        action: Reload::Drop,
        why: "the baseline already carries their effect",
    },
];

/// What the reload policy did beside one checkpoint: the payload of the reload event.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ReloadReport {
    /// The checkpoint this reload is measured against; empty when there is none.
    pub checkpoint: String,
    /// What was put back into the model-visible view, one line each.
    pub restored: Vec<String>,
    /// What was left out, one line each.
    pub dropped: Vec<String>,
    /// Code points of re-attached skill bodies, and their budget.
    pub skills_used: usize,
    pub skills_budget: usize,
}

/// `load`, plus the reload report for the checkpoint at its head (HO-16). The view may carry
/// re-attached items; rally.db is only read.
pub fn load_with_reload(db: &Database, session: &str, boundary: Boundary) -> anyhow::Result<(Vec<Message>, ReloadReport)> {
    load_with_reload_options(db, session, boundary, ReloadOptions::default())
}

/// What the reload policy may re-attach, from the location's config (HO-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReloadOptions {
    /// `handoff.enabled`: re-attach the checkpoint's structured handoff.
    pub handoff: bool,
}

impl Default for ReloadOptions {
    fn default() -> Self {
        ReloadOptions { handoff: true }
    }
}

/// [`load_with_reload`] with the location's reload options.
pub fn load_with_reload_options(
    db: &Database,
    session: &str,
    boundary: Boundary,
    options: ReloadOptions,
) -> anyhow::Result<(Vec<Message>, ReloadReport)> {
    let mut messages = load(db, session, boundary)?;
    let report = reattach_with(db, session, &mut messages, options)?;
    Ok((messages, report))
}

/// The rows one checkpoint shadows, oldest first: at most [`RELOAD_SCAN`] before it, so a long
/// session is not walked whole.
fn shadowed(db: &Database, session: &str, before: i64) -> anyhow::Result<Vec<Message>> {
    let rows: Vec<(i64, String, String, String)> = db.with(|c| {
        let mut s = c.prepare(
            "SELECT seq, id, type, data FROM session_message WHERE session_id = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
        )?;
        let mut rows: Vec<(i64, String, String, String)> = s
            .query_map(rusqlite::params![session, before, RELOAD_SCAN], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        rally_storage::stored::restore(c, &mut rows)?;
        Ok(rows)
    })?;
    let mut decoded = decode_rows(rows);
    decoded.reverse();
    Ok(decoded.into_iter().map(|(_, m)| m).collect())
}

/// Apply the reload policy beside the checkpoint at the head of `view`: re-attach the newest
/// invocation of each skill and a note naming the recent files, within their budgets. Reads
/// rally.db, writes nothing: the checkpoint shadows the rows, it does not remove them.
pub fn reattach(db: &Database, session: &str, view: &mut Vec<Message>) -> anyhow::Result<ReloadReport> {
    reattach_with(db, session, view, ReloadOptions::default())
}

/// [`reattach`] with the location's reload options.
pub fn reattach_with(
    db: &Database,
    session: &str,
    view: &mut Vec<Message>,
    options: ReloadOptions,
) -> anyhow::Result<ReloadReport> {
    let Some(checkpoint) = view.first() else { return Ok(ReloadReport::default()) };
    if !matches!(checkpoint, Message::Compaction(_)) {
        return Ok(ReloadReport::default());
    }
    let mut report =
        ReloadReport { checkpoint: checkpoint.id().to_string(), skills_budget: SKILL_REATTACH_BUDGET, ..Default::default() };
    if is_native_compaction(checkpoint) {
        report.dropped.push("native checkpoint: the provider window is replayed as-is".into());
        return Ok(report);
    }
    let seq: Option<i64> = db
        .with(|c| c.query_row("SELECT seq FROM session_message WHERE session_id = ? AND id = ?", [session, checkpoint.id()], |r| r.get(0)).optional())?;
    let Some(seq) = seq else { return Ok(report) };
    let shadowed = shadowed(db, session, seq)?;

    let mut skills: Vec<Message> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut files: Vec<String> = Vec::new();
    let (mut tool_parts, mut reasoning_parts, mut instruction_updates) = (0usize, 0usize, 0usize);
    for message in shadowed.iter().rev() {
        match message {
            Message::Skill { skill, name, text, .. } => {
                if !seen.insert(skill.clone()) {
                    continue;
                }
                let size = text.chars().count();
                if report.skills_used + size <= SKILL_REATTACH_BUDGET {
                    report.skills_used += size;
                    report.restored.push(format!("skill {name} ({skill}): {size} chars"));
                    skills.push(message.clone());
                } else {
                    report.dropped.push(format!("skill {name} ({skill}): {size} chars, over the re-attach budget"));
                }
            }
            Message::Assistant(a) => {
                for part in &a.content {
                    match part {
                        AssistantContent::Reasoning { .. } => reasoning_parts += 1,
                        AssistantContent::Tool { name, state, .. } => {
                            let input = match state {
                                ToolState::Running { input, .. }
                                | ToolState::Completed { input, .. }
                                | ToolState::Error { input, .. } => Some(input),
                                ToolState::Streaming { .. } => None,
                            };
                            let Some(input) = input else { continue };
                            tool_parts += 1;
                            if files.len() < FILE_REATTACH_LIMIT && matches!(name.as_str(), "read" | "edit" | "write" | "patch") {
                                if let Some(path) = input.get("path").or_else(|| input.get("filePath")).and_then(Value::as_str) {
                                    if !files.iter().any(|f| f == path) {
                                        files.push(path.to_string());
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Message::System { metadata: Some(metadata), .. }
                if metadata.get("notice").and_then(Value::as_str) == Some("instructions") =>
            {
                instruction_updates += 1
            }
            _ => {}
        }
    }
    if tool_parts > 0 {
        report.dropped.push(format!("{tool_parts} tool outputs (the rows stay in rally.db)"));
    }
    if reasoning_parts > 0 {
        report.dropped.push(format!("{reasoning_parts} reasoning parts"));
    }
    if instruction_updates > 0 {
        report.dropped.push(format!("{instruction_updates} superseded instruction updates"));
    }

    // HO-17: the checkpoint's structured handoff goes back first, right after the checkpoint.
    // `handoff.enabled` gates it: off, it is reported as dropped and the view stays as it was.
    let mut at = 1.min(view.len());
    match Handoff::of(checkpoint) {
        Some(_) if !options.handoff => report.dropped.push("handoff: disabled by handoff.enabled".into()),
        Some(handoff) => {
            let text = handoff.render();
            if !text.is_empty() {
                report.restored.push(format!("handoff: {} chars", text.chars().count()));
                view.insert(
                    at,
                    Message::Synthetic {
                        id: format!("reload:handoff:{}", checkpoint.id()),
                        metadata: None,
                        time: Created { created: 0 },
                        text,
                        description: Some("handoff reloaded after compaction".into()),
                    },
                );
                at += 1;
            }
        }
        None => {}
    }

    // Oldest first, so the re-attached transcript reads in order right after the checkpoint.
    skills.reverse();
    let skill_count = skills.len();
    for (offset, skill) in skills.into_iter().enumerate() {
        view.insert(at + offset, skill);
    }
    if !files.is_empty() {
        let mut listed: Vec<String> = Vec::new();
        let mut used = 120usize;
        for path in files {
            let size = path.chars().count() + 3;
            if !listed.is_empty() && used + size > FILE_REATTACH_BUDGET {
                break;
            }
            used += size;
            listed.push(path);
        }
        let mut text = String::from("<recent-files>\nRecently read or edited, most recent first; re-read one before relying on it:\n");
        for path in &listed {
            text.push_str(&format!("- {path}\n"));
        }
        text.push_str("</recent-files>");
        report.restored.push(format!("recent files: {}", listed.join(", ")));
        view.insert(
            at + skill_count,
            Message::Synthetic {
                id: "reload:recent-files".into(),
                metadata: None,
                time: Created { created: 0 },
                text,
                description: Some("reloaded after compaction".into()),
            },
        );
    }
    Ok(report)
}

// ---------------------------------------------------------------------------------------------
// HO-17: durable handoff artifact across context windows
// ---------------------------------------------------------------------------------------------

/// Version of the handoff payload.
pub const HANDOFF_VERSION: u32 = 1;
/// Code points the rendered handoff may use in the reloaded view.
pub const HANDOFF_BUDGET: usize = 2_000;
/// Cap per handoff string (objective, task title, decision, …).
pub const HANDOFF_FIELD_BUDGET: usize = 300;
/// Caps on the lists.
pub const HANDOFF_TASK_LIMIT: usize = 20;
pub const HANDOFF_LIST_LIMIT: usize = 10;

/// A task's status in the handoff. `Done` requires a verification note; a model's own claim of
/// completion is recorded as `NeedsVerification` instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffStatus {
    Pending,
    InProgress,
    Done,
    NeedsVerification,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffTask {
    pub title: String,
    pub status: HandoffStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<String>,
}

/// The shadowed range the handoff was derived from, so it can be checked against the checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffRange {
    pub start_seq: i64,
    pub end_seq: i64,
}

/// A structured handoff for a fresh context window: project state, decisions, evidence and the
/// next move. It is derived from a compaction checkpoint and stored on that checkpoint's
/// metadata in rally.db; the original messages are never removed.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    pub version: u32,
    pub objective: String,
    #[serde(default)]
    pub progress: Vec<String>,
    #[serde(default)]
    pub tasks: Vec<HandoffTask>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub constraints: Vec<String>,
    #[serde(default)]
    pub evidence: Vec<String>,
    pub next_step: String,
    #[serde(default)]
    pub open_questions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_from: Option<HandoffRange>,
}

impl Default for Handoff {
    fn default() -> Self {
        Handoff {
            version: HANDOFF_VERSION,
            objective: String::new(),
            progress: Vec::new(),
            tasks: Vec::new(),
            decisions: Vec::new(),
            constraints: Vec::new(),
            evidence: Vec::new(),
            next_step: String::new(),
            open_questions: Vec::new(),
            derived_from: None,
        }
    }
}

fn short(text: &str) -> String {
    let text = text.trim();
    if text.chars().count() <= HANDOFF_FIELD_BUDGET {
        return text.to_string();
    }
    let head: String = text.chars().take(HANDOFF_FIELD_BUDGET - 1).collect();
    format!("{head}…")
}

fn clean_bullet(line: &str) -> String {
    let line = line.trim();
    let line = line.strip_prefix("- ").unwrap_or(line);
    if let Some((number, rest)) = line.split_once(". ")
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit())
    {
        return rest.trim().to_string();
    }
    line.trim().to_string()
}

fn bullets(checkpoint: &crate::compaction::Checkpoint, heading: &str) -> Vec<String> {
    checkpoint
        .section(heading)
        .unwrap_or("")
        .lines()
        .map(clean_bullet)
        .filter(|line| !line.is_empty() && line != "(none)")
        .map(|line| short(&line))
        .collect()
}

impl Handoff {
    /// Project a checkpoint into the handoff. Every task starts untrusted: a "Done" line from the
    /// summary carries no verifier result, so [`Handoff::validate`] moves it to
    /// `NeedsVerification`.
    pub fn from_checkpoint(text: &str, shadowed: &Value) -> Handoff {
        let checkpoint = crate::compaction::parse_checkpoint(text);
        let mut tasks: Vec<HandoffTask> = Vec::new();
        let mut push = |title: String, status: HandoffStatus| {
            if tasks.len() < HANDOFF_TASK_LIMIT {
                tasks.push(HandoffTask { title, status, verification: None });
            }
        };
        for title in bullets(&checkpoint, "In progress") {
            push(title, HandoffStatus::InProgress);
        }
        for title in bullets(&checkpoint, "Done") {
            push(title, HandoffStatus::Done);
        }
        for title in bullets(&checkpoint, "Next") {
            push(title, HandoffStatus::Pending);
        }
        for title in bullets(&checkpoint, "Unverified") {
            push(title, HandoffStatus::NeedsVerification);
        }
        let next = bullets(&checkpoint, "Next");
        let mut open = bullets(&checkpoint, "Pending asks");
        open.extend(bullets(&checkpoint, "Unverified"));
        open.truncate(HANDOFF_LIST_LIMIT);
        let range = |key: &str| shadowed.get(key).and_then(Value::as_i64);
        let mut handoff = Handoff {
            version: HANDOFF_VERSION,
            objective: short(&bullets(&checkpoint, "Goal").join(" ")),
            progress: bullets(&checkpoint, "Done").into_iter().take(HANDOFF_LIST_LIMIT).collect(),
            tasks,
            decisions: bullets(&checkpoint, "Decisions").into_iter().take(HANDOFF_LIST_LIMIT).collect(),
            constraints: bullets(&checkpoint, "Constraints").into_iter().take(HANDOFF_LIST_LIMIT).collect(),
            evidence: bullets(&checkpoint, "Exact identifiers").into_iter().take(HANDOFF_LIST_LIMIT).collect(),
            next_step: next.first().cloned().unwrap_or_else(|| "Continue from the checkpoint.".into()),
            open_questions: open,
            derived_from: match (range("startSeq"), range("endSeq")) {
                (Some(start_seq), Some(end_seq)) => Some(HandoffRange { start_seq, end_seq }),
                _ => None,
            },
        };
        handoff.validate();
        handoff
    }

    /// Enforce the one rule a summary cannot: `Done` needs a verification note. Returns the titles
    /// that were downgraded to `NeedsVerification`.
    pub fn validate(&mut self) -> Vec<String> {
        let mut downgraded = Vec::new();
        for task in &mut self.tasks {
            if task.status == HandoffStatus::Done && task.verification.as_deref().is_none_or(|v| v.trim().is_empty()) {
                task.status = HandoffStatus::NeedsVerification;
                downgraded.push(task.title.clone());
            }
        }
        downgraded
    }

    /// Whether the handoff carries anything worth re-injecting.
    pub fn is_empty(&self) -> bool {
        self.objective.is_empty()
            && self.tasks.is_empty()
            && self.decisions.is_empty()
            && self.evidence.is_empty()
            && self.open_questions.is_empty()
            && self.progress.is_empty()
    }

    /// The handoff recorded on a checkpoint, if any.
    pub fn of(checkpoint: &Message) -> Option<Handoff> {
        let Message::Compaction(c) = checkpoint else { return None };
        serde_json::from_value(c.metadata.as_ref()?.get("handoff")?.clone()).ok()
    }

    /// A bounded text block for the model. Never over [`HANDOFF_BUDGET`].
    pub fn render(&self) -> String {
        let list = |title: &str, items: &[String], out: &mut String| {
            if items.is_empty() {
                return;
            }
            out.push_str(&format!("{title}:\n"));
            for item in items {
                out.push_str(&format!("- {item}\n"));
            }
        };
        let mut out = format!(
            "<handoff version=\"{}\" note=\"derived from the compaction checkpoint; rally.db keeps the original history\">\n",
            self.version
        );
        if !self.objective.is_empty() {
            out.push_str(&format!("Objective: {}\n", self.objective));
        }
        if !self.tasks.is_empty() {
            out.push_str("Tasks:\n");
            for task in &self.tasks {
                let status = match task.status {
                    HandoffStatus::Pending => "pending",
                    HandoffStatus::InProgress => "in_progress",
                    HandoffStatus::Done => "done",
                    HandoffStatus::NeedsVerification => "needs_verification",
                    HandoffStatus::Blocked => "blocked",
                };
                match &task.verification {
                    Some(v) => out.push_str(&format!("- [{status}] {} (verified: {v})\n", task.title)),
                    None => out.push_str(&format!("- [{status}] {}\n", task.title)),
                }
            }
        }
        list("Progress", &self.progress, &mut out);
        list("Decisions", &self.decisions, &mut out);
        list("Constraints", &self.constraints, &mut out);
        list("Evidence", &self.evidence, &mut out);
        if !self.next_step.is_empty() {
            out.push_str(&format!("Next move: {}\n", self.next_step));
        }
        list("Open questions", &self.open_questions, &mut out);
        out.push_str("</handoff>");
        if out.chars().count() > HANDOFF_BUDGET {
            let head: String = out.chars().take(HANDOFF_BUDGET.saturating_sub(14)).collect();
            out = format!("{head}\n[truncated]");
        }
        out
    }
}



/// Whether a message is a re-attached view item (handoff, recent-files note) rather than
/// conversation content. Reload artifacts are part of the checkpoint's view, not new work to
/// compact.
pub fn is_reload_artifact(message: &Message) -> bool {
    matches!(message, Message::Synthetic { id, .. } if id.starts_with("reload:"))
}

/// The range a checkpoint shadows, as recorded on its metadata: the model no longer sees these
/// rows, but they are still in rally.db.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShadowedRange {
    pub start_seq: i64,
    pub end_seq: i64,
    pub token_count: u64,
    #[serde(default)]
    pub messages: u64,
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub variant: Option<String>,
}

impl ShadowedRange {
    /// The range a checkpoint recorded, if it recorded one.
    pub fn of(checkpoint: &Message) -> Option<ShadowedRange> {
        let Message::Compaction(c) = checkpoint else { return None };
        serde_json::from_value(c.metadata.as_ref()?.get("shadowed")?.clone()).ok()
    }
}

/// The stored messages in a shadowed range, oldest first: the explicit recovery path (HO-15).
/// Nothing here is ever re-injected into a request automatically.
pub fn shadowed_messages(db: &Database, session: &str, range: &ShadowedRange) -> anyhow::Result<Vec<(i64, Message)>> {
    Ok(rows(db, session, Some(range.start_seq), Some(range.end_seq))?
        .into_iter()
        .filter(|(seq, _)| *seq >= range.start_seq && *seq < range.end_seq)
        .collect())
}

/// The newest checkpoint's shadowed range and the rows it hides, read on demand: what a recovery
/// command shows. It is never part of the normal request.
pub fn recover_shadowed(db: &Database, session: &str) -> anyhow::Result<Option<(ShadowedRange, Vec<(i64, Message)>)>> {
    let data: Option<String> = db.with(|c| {
        c.query_row(
            "SELECT data FROM session_message WHERE session_id = ? AND type = 'compaction' AND json_extract(data, '$.status') = 'completed' ORDER BY seq DESC LIMIT 1",
            [session],
            |r| r.get(0),
        )
        .optional()
    })?;
    let Some(checkpoint) = data.and_then(|data| Message::from_row("checkpoint", "compaction", &data).ok()) else {
        return Ok(None);
    };
    let Some(range) = ShadowedRange::of(&checkpoint) else { return Ok(None) };
    let messages = shadowed_messages(db, session, &range)?;
    Ok(Some((range, messages)))
}
