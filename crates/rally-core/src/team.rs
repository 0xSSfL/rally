//! Durable state for one explicitly admitted collaboration generation.
//!
//! Session ancestry describes how a child was spawned, not whether it belongs
//! to a team. The generation row records the Lead's admission decision, member
//! status and finite budgets so that idle and restart do not erase authority.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use rally_tools::host::{TeamGeneration, TeamMember};

pub(crate) const MESSAGE_LIMIT: u64 = 64;
pub(crate) const WAKE_LIMIT: u64 = 16;

/// Preserve an anyhow cause when crossing Database::with's rusqlite-only closure boundary.
pub(crate) fn sql_error(error: anyhow::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(error.into_boxed_dyn_error())
}

/// The advertised maximum is eight workers plus the Lead.
pub(crate) const MEMBER_LIMIT: usize = 9;

const GENERATION_PREFIX: &str = "team-generation:";
const ACTIVE_PREFIX: &str = "team-active:";
const BOARD_REVISION_PREFIX: &str = "team-board-revision:";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Member {
    pub session_id: String,
    pub name: Option<String>,
    pub role: String,
    #[serde(default = "yes")]
    pub active: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct State {
    pub root: String,
    pub id: String,
    pub lead: String,
    pub status: String,
    pub messages_max: u64,
    pub wakeups_max: u64,
    pub messages_used: u64,
    pub wakeups_used: u64,
    pub members: Vec<Member>,
}

pub(crate) struct CloseResult {
    pub members: Vec<String>,
    pub board_revision: Option<u64>,
}

pub(crate) struct SessionCleanup {
    pub interrupt: Vec<String>,
    pub board_updates: Vec<(String, u64)>,
}

pub(crate) fn publish_board_updates(bus: &crate::bus::Bus, updates: &[(String, u64)]) {
    for (root, revision) in updates {
        bus.publish(
            "team.board.updated",
            serde_json::json!({"rootSessionID": root, "revision": revision}),
            None,
        );
    }
}

impl State {
    pub fn public(&self) -> TeamGeneration {
        TeamGeneration { id: self.id.clone(), status: self.status.clone() }
    }

    pub fn public_members(&self) -> Vec<TeamMember> {
        self.members
            .iter()
            .filter(|m| m.active)
            .map(|m| TeamMember { session_id: m.session_id.clone(), name: m.name.clone(), role: m.role.clone() })
            .collect()
    }

    pub fn has_member(&self, session_id: &str) -> bool {
        self.members.iter().any(|m| m.active && m.session_id == session_id)
    }
}

pub(crate) fn key(root: &str, generation: &str) -> String {
    format!("{GENERATION_PREFIX}{root}:{generation}")
}

fn active_key(root: &str) -> String {
    format!("{ACTIVE_PREFIX}{root}")
}

pub(crate) fn kv_get(c: &Connection, key: &str) -> anyhow::Result<Option<serde_json::Value>> {
    let raw: Option<String> = c.query_row("SELECT value FROM kv WHERE key = ?", [key], |r| r.get(0)).optional()?;
    raw.map(|raw| serde_json::from_str(&raw).map_err(Into::into)).transpose()
}

pub(crate) fn kv_put(c: &Connection, key: &str, value: &serde_json::Value) -> anyhow::Result<()> {
    let now = rally_storage::db::now_ms();
    c.execute(
        "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?, ?, ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, time_updated = excluded.time_updated",
        params![key, value.to_string(), now, now],
    )?;
    Ok(())
}

pub(crate) fn kv_remove(c: &Connection, key: &str) -> anyhow::Result<()> {
    c.execute("DELETE FROM kv WHERE key = ?", [key])?;
    Ok(())
}

pub(crate) fn kv_scan(c: &Connection, prefix: &str) -> anyhow::Result<Vec<(String, serde_json::Value)>> {
    let mut statement = c.prepare("SELECT key, value FROM kv WHERE substr(key, 1, ?) = ? ORDER BY key")?;
    let rows = statement
        .query_map(params![prefix.len() as i64, prefix], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(key, raw)| {
            let value = serde_json::from_str(&raw)
                .map_err(|e| anyhow::anyhow!("TEAM_STATE_CORRUPT: invalid JSON at {key}: {e}"))?;
            Ok((key, value))
        })
        .collect()
}

pub(crate) fn bump_board_revision(c: &Connection, root: &str) -> anyhow::Result<u64> {
    let key = format!("{BOARD_REVISION_PREFIX}{root}");
    let previous = kv_get(c, &key)?.and_then(|v| v.as_u64()).unwrap_or(0);
    let revision = previous.saturating_add(1);
    kv_put(c, &key, &serde_json::Value::from(revision))?;
    Ok(revision)
}

pub(crate) fn board_revision(c: &Connection, root: &str) -> anyhow::Result<u64> {
    let key = format!("{BOARD_REVISION_PREFIX}{root}");
    Ok(kv_get(c, &key)?.and_then(|v| v.as_u64()).unwrap_or(0))
}

pub(crate) fn load(c: &Connection, root: &str, generation: &str) -> anyhow::Result<Option<State>> {
    let raw: Option<String> = c
        .query_row("SELECT value FROM kv WHERE key = ?", [key(root, generation)], |r| r.get(0))
        .optional()?;
    Ok(raw.and_then(|raw| serde_json::from_str(&raw).ok()))
}

pub(crate) fn open_memberships(db: &rally_storage::Database, session_id: &str) -> anyhow::Result<Vec<State>> {
    db.with(|c| open_memberships_conn(c, session_id))
}

pub(crate) fn open_states(db: &rally_storage::Database) -> anyhow::Result<Vec<State>> {
    db.with(|c| {
        kv_scan(c, GENERATION_PREFIX)
            .map_err(sql_error)
            .and_then(|rows| {
                rows.into_iter()
                    .map(|(_, value)| serde_json::from_value::<State>(value)
                        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
    })
}

/// Recipients with a still-pending authorized team message. Startup uses this to restore the
/// post-commit wake edge if the process died after committing the inbox row but before waking.
pub(crate) fn pending_wake_targets(
    db: &rally_storage::Database,
    bus: &crate::bus::Bus,
) -> anyhow::Result<Vec<String>> {
    let mut targets = std::collections::BTreeSet::new();
    for state in open_states(db)?.into_iter().filter(|state| state.status == "open") {
        for member in state.members.into_iter().filter(|member| member.active) {
            if crate::inbox::list(bus, &member.session_id)?.into_iter().any(|row| {
                row.payload.get("metadata").and_then(|metadata| metadata.get("teamMessage"))
                    .and_then(|message| message.get("generationID")).and_then(serde_json::Value::as_str)
                    == Some(state.id.as_str())
                    && message_authorized(db, &row)
            }) {
                targets.insert(member.session_id);
            }
        }
    }
    Ok(targets.into_iter().collect())
}

pub(crate) fn open_memberships_conn(c: &Connection, session_id: &str) -> rusqlite::Result<Vec<State>> {
    let mut statement = c.prepare("SELECT value FROM kv WHERE substr(key, 1, ?) = ? ORDER BY key")?;
    let rows = statement
        .query_map(params![GENERATION_PREFIX.len() as i64, GENERATION_PREFIX], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|raw| serde_json::from_str::<State>(&raw)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))))
        .collect::<rusqlite::Result<Vec<_>>>()
        .map(|states| states.into_iter().filter(|state| state.status == "open" && state.has_member(session_id)).collect())
}

pub(crate) fn active(c: &Connection, root: &str) -> anyhow::Result<Option<State>> {
    let id: Option<String> = c
        .query_row("SELECT value FROM kv WHERE key = ?", [active_key(root)], |r| r.get::<_, String>(0))
        .optional()?;
    let Some(id) = id else { return Ok(None) };
    let id = serde_json::from_str::<String>(&id).unwrap_or(id);
    load(c, root, &id)
}

pub(crate) fn store(c: &Connection, state: &State) -> anyhow::Result<()> {
    let now = rally_storage::db::now_ms();
    c.execute(
        "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?, ?, ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, time_updated = excluded.time_updated",
        params![key(&state.root, &state.id), serde_json::to_string(state)?, now, now],
    )?;
    Ok(())
}

fn store_active(c: &Connection, root: &str, generation: &str) -> anyhow::Result<()> {
    let now = rally_storage::db::now_ms();
    c.execute(
        "INSERT INTO kv (key, value, time_created, time_updated) VALUES (?, ?, ?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, time_updated = excluded.time_updated",
        params![active_key(root), serde_json::to_string(generation)?, now, now],
    )?;
    Ok(())
}

pub(crate) fn session_details(
    c: &Connection,
    session: &str,
) -> anyhow::Result<Option<(String, Option<String>, bool, Option<String>, Option<String>)>> {
    let row = c
        .query_row(
            "SELECT project_id, metadata, time_archived, agent FROM session_v2 WHERE id = ?",
            [session],
            |r| {
                let project: String = r.get(0)?;
                let metadata: Option<String> = r.get(1)?;
                let archived: Option<i64> = r.get(2)?;
                let agent: Option<String> = r.get(3)?;
                Ok((project, metadata, archived.is_some(), agent))
            },
        )
        .optional()?;
    Ok(row.map(|(project, raw, archived, agent)| {
        let metadata = raw
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .unwrap_or_default();
        let name = metadata.get("agentName").and_then(serde_json::Value::as_str).map(str::to_string);
        // A user-editable display name/metadata field must never grant a collaboration role.
        // Only the selected agent identity marks the built-in independent reviewer.
        let role = agent.as_deref().map(str::to_ascii_lowercase).and_then(|agent| {
            (agent == "review" || agent == "reviewer" || agent.contains("reviewer"))
                .then(|| "reviewer".to_string())
        });
        (project, name, archived, agent, role)
    }))
}

/// Persist a new generation in the same transaction as its onboarding inbox events.
pub(crate) fn admit(c: &Connection, state: &State) -> anyhow::Result<u64> {
    if let Some(previous) = active(c, &state.root)? {
        if previous.status == "open" {
            anyhow::bail!("TEAM_ALREADY_OPEN: close the current generation before opening another");
        }
    }
    store(c, state)?;
    store_active(c, &state.root, &state.id)?;
    bump_board_revision(c, &state.root)
}

/// Validate and charge a message inside the inbox event transaction.
pub(crate) fn charge_message(
    c: &Connection,
    root: &str,
    generation: &str,
    sender: &str,
    target: &str,
    starts_wake: bool,
) -> anyhow::Result<(u64, u64)> {
    let mut state = load(c, root, generation)?.ok_or_else(|| anyhow::anyhow!("TEAM_GENERATION_NOT_FOUND"))?;
    if state.status != "open" {
        anyhow::bail!("TEAM_CLOSED");
    }
    if !state.has_member(sender) || !state.has_member(target) {
        anyhow::bail!("TEAM_MEMBER_REQUIRED");
    }
    if state
        .members
        .iter()
        .any(|m| m.active && (m.session_id == sender || m.session_id == target) && m.role == "reviewer")
    {
        anyhow::bail!("TEAM_REVIEWER_ISOLATED");
    }
    if sender == target {
        anyhow::bail!("TEAM_SELF_MESSAGE");
    }
    for id in [sender, target] {
        let Some((_, _, archived, _, _)) = session_details(c, id)? else {
            anyhow::bail!("TEAM_SESSION_NOT_FOUND");
        };
        if archived {
            anyhow::bail!("TEAM_MEMBER_ARCHIVED");
        }
    }
    if state.messages_used >= state.messages_max.min(MESSAGE_LIMIT) {
        anyhow::bail!("TEAM_MESSAGE_BUDGET_EXHAUSTED");
    }
    if starts_wake && state.wakeups_used >= state.wakeups_max.min(WAKE_LIMIT) {
        anyhow::bail!("TEAM_WAKE_BUDGET_EXHAUSTED");
    }
    state.messages_used += 1;
    if starts_wake {
        state.wakeups_used += 1;
    }
    let used = (state.messages_used, state.wakeups_used);
    store(c, &state)?;
    Ok(used)
}

/// Admit a newly-created child and durably queue trusted onboarding in the same transaction.
/// An existing active member is idempotent and does not consume another message budget.
pub(crate) fn admit_member(
    c: &Connection,
    root: &str,
    generation: &str,
    lead: &str,
    member: Member,
) -> anyhow::Result<(State, bool)> {
    let mut state = load(c, root, generation)?.ok_or_else(|| anyhow::anyhow!("TEAM_GENERATION_NOT_FOUND"))?;
    if state.status != "open" {
        anyhow::bail!("TEAM_CLOSED");
    }
    if state.lead != lead || state.root != lead {
        anyhow::bail!("TEAM_LEAD_REQUIRED");
    }
    if let Some(existing) = state.members.iter().find(|m| m.session_id == member.session_id) {
        if existing.active {
            return Ok((state, false));
        }
        anyhow::bail!("TEAM_MEMBER_RETIRED");
    }
    for (_, raw) in kv_scan(c, GENERATION_PREFIX)? {
        let other: State = serde_json::from_value(raw)?;
        if other.id != generation && other.status == "open" && other.has_member(&member.session_id) {
            anyhow::bail!("TEAM_MEMBER_ALREADY_ACTIVE: session belongs to another open generation");
        }
    }
    // The independent reviewer is a separate role, not one of the eight worker slots.
    if member.role != "reviewer"
        && state.members.iter().filter(|member| member.active && member.role != "reviewer").count() >= MEMBER_LIMIT
    {
        anyhow::bail!("TEAM_MEMBER_LIMIT");
    }
    if member.role == "reviewer" && state.members.iter().any(|member| member.active && member.role == "reviewer") {
        anyhow::bail!("TEAM_REVIEWER_EXISTS: a generation may have only one independent reviewer");
    }
    if state.messages_used >= state.messages_max.min(MESSAGE_LIMIT) {
        anyhow::bail!("TEAM_MESSAGE_BUDGET_EXHAUSTED");
    }
    state.messages_used += 1;
    state.members.push(member);
    store(c, &state)?;
    Ok((state, true))
}

fn release_generation_work(c: &Connection, state: &State, members: &[String]) -> anyhow::Result<Option<u64>> {
    let member_set: std::collections::HashSet<&str> = members.iter().map(String::as_str).collect();
    let claim_prefix = format!("team-claim:{}:{}:", state.root, state.id);
    let mut changed = false;
    for (key, claim) in kv_scan(c, &claim_prefix)? {
        if member_set.contains(claim.get("sessionID").and_then(serde_json::Value::as_str).unwrap_or_default()) {
            kv_remove(c, &key)?;
            changed = true;
        }
    }

    let task_prefix = format!("team:{}:task:", state.root);
    for (key, mut task) in kv_scan(c, &task_prefix)? {
        if task.get("generationID").and_then(serde_json::Value::as_str) != Some(state.id.as_str()) {
            continue;
        }
        let Some(owner) = task.get("ownerSession").and_then(serde_json::Value::as_str) else { continue };
        if !member_set.contains(owner) {
            continue;
        }
        let task_id = task.get("id").and_then(serde_json::Value::as_u64).unwrap_or(0);
        if !matches!(task.get("status").and_then(serde_json::Value::as_str), Some("complete" | "deleted")) {
            task["status"] = serde_json::Value::String("pending".into());
        }
        task["owner"] = serde_json::Value::Null;
        task["ownerSession"] = serde_json::Value::Null;
        let revision = task.get("revision").and_then(serde_json::Value::as_u64).unwrap_or(0);
        task["revision"] = serde_json::Value::from(revision.saturating_add(1));
        kv_put(c, &key, &task)?;
        for (claim_key, claim) in kv_scan(c, &claim_prefix)? {
            if claim.get("taskID").and_then(serde_json::Value::as_u64) == Some(task_id) {
                kv_remove(c, &claim_key)?;
            }
        }
        changed = true;
    }
    if changed { Ok(Some(bump_board_revision(c, &state.root)?)) } else { Ok(None) }
}

/// Release unfinished task ownership for a terminal worker without retiring its generation
/// membership. This lets the Lead reassign work after a failed or unexpectedly completed child.
pub(crate) fn release_task_ownership_for_session(
    c: &Connection,
    session_id: &str,
) -> anyhow::Result<Vec<(String, u64)>> {
    let generations = kv_scan(c, GENERATION_PREFIX)?;
    let mut updates = Vec::new();
    for (_, raw) in generations {
        let state: State = serde_json::from_value(raw)?;
        if state.status != "open" || !state.has_member(session_id) {
            continue;
        }
        let task_prefix = format!("team:{}:task:", state.root);
        let claim_prefix = format!("team-claim:{}:{}:", state.root, state.id);
        let claims = kv_scan(c, &claim_prefix)?;
        let mut changed = false;
        for (task_key, mut task) in kv_scan(c, &task_prefix)? {
            if task.get("generationID").and_then(serde_json::Value::as_str) != Some(state.id.as_str())
                || task.get("ownerSession").and_then(serde_json::Value::as_str) != Some(session_id)
                || task.get("status").and_then(serde_json::Value::as_str) != Some("in_progress")
            {
                continue;
            }
            let task_id = task.get("id").and_then(serde_json::Value::as_u64);
            task["status"] = serde_json::Value::String("pending".into());
            task["owner"] = serde_json::Value::Null;
            task["ownerSession"] = serde_json::Value::Null;
            let revision = task.get("revision").and_then(serde_json::Value::as_u64).unwrap_or(0);
            task["revision"] = serde_json::Value::from(revision.saturating_add(1));
            kv_put(c, &task_key, &task)?;
            for (claim_key, claim) in &claims {
                if claim.get("taskID").and_then(serde_json::Value::as_u64) == task_id {
                    kv_remove(c, claim_key)?;
                }
            }
            changed = true;
        }
        if changed {
            updates.push((state.root.clone(), bump_board_revision(c, &state.root)?));
        }
    }
    Ok(updates)
}

pub(crate) fn close(c: &Connection, root: &str, generation: &str, caller: &str) -> anyhow::Result<CloseResult> {
    let mut state = load(c, root, generation)?.ok_or_else(|| anyhow::anyhow!("TEAM_GENERATION_NOT_FOUND"))?;
    if state.lead != caller || state.root != caller {
        anyhow::bail!("TEAM_LEAD_REQUIRED");
    }
    // Return the full generation member set even on a retry. Cleanup after a crash between the
    // durable close and inbox cancellation is therefore idempotent.
    let was_open = state.status == "open";
    let members: Vec<String> = state.members.iter().map(|m| m.session_id.clone()).collect();
    state.status = "closed".into();
    for member in &mut state.members {
        member.active = false;
    }
    store(c, &state)?;
    let mut board_revision = release_generation_work(c, &state, &members)?;
    if was_open && board_revision.is_none() {
        board_revision = Some(bump_board_revision(c, root)?);
    }
    Ok(CloseResult { members, board_revision })
}

/// Close a Lead's generation or retire an individually cancelled/archived member.
/// Called from the cancellation/archive transaction while the shared team gate is held.
pub(crate) fn close_for_session(c: &Connection, session_id: &str) -> anyhow::Result<SessionCleanup> {
    let prefix = GENERATION_PREFIX;
    let mut statement = c.prepare("SELECT key, value FROM kv WHERE substr(key, 1, ?) = ? ORDER BY key")?;
    let rows: Vec<(String, String)> = statement
        .query_map(params![prefix.len() as i64, prefix], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut interrupt = Vec::new();
    let mut board_updates = Vec::new();
    for (_, raw) in rows {
        let Ok(mut state) = serde_json::from_str::<State>(&raw) else { continue };
        if state.status != "open" || !state.members.iter().any(|m| m.active && m.session_id == session_id) {
            continue;
        }
        let was_open = state.status == "open";
        let mut affected = Vec::new();
        if state.lead == session_id {
            state.status = "closed".into();
            for member in &mut state.members {
                if member.active && member.session_id != session_id {
                    interrupt.push(member.session_id.clone());
                }
                if member.active {
                    affected.push(member.session_id.clone());
                }
                member.active = false;
            }
        } else if let Some(member) = state.members.iter_mut().find(|m| m.session_id == session_id) {
            member.active = false;
            affected.push(session_id.to_string());
        }
        store(c, &state)?;
        let mut revision = release_generation_work(c, &state, &affected)?;
        if was_open && state.status == "closed" && revision.is_none() {
            revision = Some(bump_board_revision(c, &state.root)?);
        }
        if let Some(revision) = revision {
            board_updates.push((state.root.clone(), revision));
        }
    }
    interrupt.sort();
    interrupt.dedup();
    Ok(SessionCleanup { interrupt, board_updates })
}

/// A queued message can outlive a crash that happened after team closure. Revalidate its trusted
/// envelope at promotion time so stale persisted inbox rows cannot wake a cancelled generation.
pub(crate) fn message_authorized(db: &rally_storage::Database, row: &crate::inbox::InboxRow) -> bool {
    let Some(message) = row.payload.get("metadata").and_then(|m| m.get("teamMessage")) else {
        return true;
    };
    let Some(root) = message.get("rootSessionID").and_then(serde_json::Value::as_str) else { return false };
    let Some(generation) = message.get("generationID").and_then(serde_json::Value::as_str) else { return false };
    let Some(sender) = message.get("senderSessionID").and_then(serde_json::Value::as_str) else { return false };
    let Some(target) = message.get("targetSessionID").and_then(serde_json::Value::as_str) else { return false };
    if target != row.session_id {
        return false;
    }
    db.with(|c| {
        let state = load(c, root, generation).map_err(sql_error)?;
        Ok(state.is_some_and(|s| s.status == "open" && s.has_member(sender) && s.has_member(target)))
    })
    .unwrap_or(false)
}
