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
    /// Session totals when this member joined the generation (HO-29). Spend is the growth since
    /// then, so the Lead's work before the team existed is never charged to it.
    #[serde(default)]
    pub baseline_tokens: u64,
    #[serde(default)]
    pub baseline_cost: f64,
}

fn yes() -> bool {
    true
}

/// Conservative defaults of a generation budget (HO-29): high enough that a normal team never
/// meets them, low enough to stop a runaway one. `team.budget.*` overrides each.
pub(crate) const DEFAULT_MAX_TOKENS: u64 = 2_000_000;
pub(crate) const DEFAULT_MAX_COST: f64 = 20.0;
pub(crate) const DEFAULT_MAX_WALL_SECONDS: u64 = 7_200;

/// The effort a generation may spend: processed tokens, USD and wall seconds, plus the active
/// member cap. Stored in the generation row (the existing kv state), never a second store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Budget {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_wall_seconds: Option<u64>,
    /// Additional cap on active non-reviewer members. Never raises [`MEMBER_LIMIT`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_active_members: Option<u64>,
    /// Generation start (epoch ms), for the wall-clock dimension.
    #[serde(default)]
    pub created: u64,
    /// The one breach that closed the generation. Present means the terminal event was emitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exceeded: Option<BudgetExceeded>,
}

impl Default for Budget {
    fn default() -> Self {
        Budget {
            enabled: true,
            max_tokens: Some(DEFAULT_MAX_TOKENS),
            max_cost: Some(DEFAULT_MAX_COST),
            max_wall_seconds: Some(DEFAULT_MAX_WALL_SECONDS),
            max_active_members: None,
            created: 0,
            exceeded: None,
        }
    }
}

/// A budget breach, stored once so the terminal event cannot repeat on a retry or a concurrent
/// check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BudgetExceeded {
    /// `tokens`, `cost`, `wall_seconds` or `active_members`.
    pub reason: String,
    pub tokens: u64,
    pub cost: f64,
    pub elapsed_seconds: u64,
    pub at: u64,
}

/// What a generation has spent so far.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Spend {
    pub tokens: u64,
    pub cost: f64,
    pub elapsed_seconds: u64,
}

impl Budget {
    /// A budget from resolved settings; `max_active_members` is clamped so it can only lower the
    /// existing membership limit.
    pub fn new(
        max_tokens: Option<u64>,
        max_cost: Option<f64>,
        max_wall_seconds: Option<u64>,
        max_active_members: Option<u64>,
        created: u64,
    ) -> Self {
        Budget {
            enabled: true,
            max_tokens,
            max_cost,
            max_wall_seconds,
            max_active_members: max_active_members.map(|m| m.min(MEMBER_LIMIT as u64)),
            created,
            exceeded: None,
        }
    }

    /// The effective cap on active non-reviewer members: the budget may only lower [`MEMBER_LIMIT`].
    pub fn member_cap(&self) -> usize {
        match self.max_active_members {
            Some(m) => (m as usize).min(MEMBER_LIMIT),
            None => MEMBER_LIMIT,
        }
    }

    /// The first dimension `spend` has reached, in a fixed order. `None` when the budget is off or
    /// nothing is capped. Reaching a limit counts as exceeded: the next unit would pass it.
    pub fn check(&self, spend: Spend, now: u64) -> Option<BudgetExceeded> {
        if !self.enabled {
            return None;
        }
        let reason = if self.max_tokens.is_some_and(|max| spend.tokens >= max) {
            "tokens"
        } else if self.max_cost.is_some_and(|max| spend.cost >= max) {
            "cost"
        } else if self.max_wall_seconds.is_some_and(|max| spend.elapsed_seconds >= max) {
            "wall_seconds"
        } else {
            return None;
        };
        Some(BudgetExceeded {
            reason: reason.into(),
            tokens: spend.tokens,
            cost: spend.cost,
            elapsed_seconds: spend.elapsed_seconds,
            at: now,
        })
    }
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
    /// HO-29: none on generations written before the budget existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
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
    // The independent reviewer is a separate role, not one of the eight worker slots. A configured
    // generation budget may lower the cap further, never raise it (HO-29).
    let cap = state.budget.as_ref().map(Budget::member_cap).unwrap_or(MEMBER_LIMIT);
    if member.role != "reviewer"
        && state.members.iter().filter(|member| member.active && member.role != "reviewer").count() >= cap
    {
        if cap < MEMBER_LIMIT {
            anyhow::bail!("TEAM_BUDGET_EXCEEDED: active member limit reached ({cap})");
        }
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

/// A generation's session totals, as the projector maintains them. `None` for a session row that
/// no longer exists (deleted), which contributes nothing instead of failing the check.
pub(crate) fn session_totals(c: &Connection, session: &str) -> anyhow::Result<Option<(u64, f64)>> {
    let row: Option<([i64; 5], f64)> = c
        .query_row(
            "SELECT tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, tokens_cache_write, cost \
             FROM session_v2 WHERE id = ?",
            [session],
            |r| {
                Ok((
                    [r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?],
                    r.get::<_, f64>(5)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(|(parts, cost)| (parts.iter().map(|v| (*v).max(0) as u64).sum(), cost)))
}

/// What the generation has spent since it was created: the growth of each member's session totals
/// over its admission baseline. A fork starts its own totals at zero, so the parent prefix it can
/// read is never counted twice; only each session's own growth is summed, once per member.
pub(crate) fn generation_spend(c: &Connection, state: &State, now: u64) -> anyhow::Result<Spend> {
    let mut tokens = 0u64;
    let mut cost = 0.0f64;
    let mut seen: Vec<&str> = Vec::new();
    for member in &state.members {
        if seen.contains(&member.session_id.as_str()) {
            continue;
        }
        seen.push(&member.session_id);
        let Some((total_tokens, total_cost)) = session_totals(c, &member.session_id)? else { continue };
        tokens = tokens.saturating_add(total_tokens.saturating_sub(member.baseline_tokens));
        cost += (total_cost - member.baseline_cost).max(0.0);
    }
    let created = state.budget.as_ref().map(|b| b.created).unwrap_or(now);
    Ok(Spend { tokens, cost, elapsed_seconds: now.saturating_sub(created) / 1_000 })
}

/// What [`close_for_budget`] closed: the members to interrupt, the board revision to publish and
/// the breach that caused it.
pub(crate) struct BudgetClosure {
    pub members: Vec<String>,
    pub board_revision: Option<u64>,
    pub exceeded: BudgetExceeded,
}

/// Close an open generation because it reached its budget. Idempotent: only the first caller gets
/// the closure, so the terminal event is published exactly once even from concurrent checks.
pub(crate) fn close_for_budget(
    c: &Connection,
    root: &str,
    generation: &str,
    exceeded: BudgetExceeded,
) -> anyhow::Result<Option<BudgetClosure>> {
    let Some(mut state) = load(c, root, generation)? else { return Ok(None) };
    if state.status != "open" {
        return Ok(None);
    }
    let Some(budget) = state.budget.as_mut() else { return Ok(None) };
    if budget.exceeded.is_some() {
        return Ok(None);
    }
    budget.exceeded = Some(exceeded.clone());
    state.status = "closed".into();
    let members: Vec<String> = state.members.iter().map(|m| m.session_id.clone()).collect();
    for member in &mut state.members {
        member.active = false;
    }
    store(c, &state)?;
    let mut board_revision = release_generation_work(c, &state, &members)?;
    if board_revision.is_none() {
        board_revision = Some(bump_board_revision(c, root)?);
    }
    Ok(Some(BudgetClosure { members, board_revision, exceeded }))
}

/// The read-only budget row the Factory Board shows for one `team-generation:` value (HO-29).
/// Numbers only: no session text, no credential.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BudgetBoard {
    pub tokens_used: u64,
    pub tokens_limit: Option<u64>,
    pub cost_used: f64,
    pub cost_limit: Option<f64>,
    pub wall_seconds: u64,
    pub wall_limit: Option<u64>,
    pub members_active: usize,
    pub members_limit: Option<u64>,
    /// The breach that closed the generation, if one did.
    pub exceeded: Option<String>,
}

impl BudgetBoard {
    /// One line for the board: used/limit per budget, and the breach when there is one.
    pub fn summary(&self) -> String {
        fn limit(v: Option<u64>) -> String {
            v.map(|v| v.to_string()).unwrap_or_else(|| "none".into())
        }
        let mut out = format!(
            "tokens {}/{} · cost ${:.2}/${} · wall {}s/{}s · members {}/{}",
            self.tokens_used,
            limit(self.tokens_limit),
            self.cost_used,
            self.cost_limit.map(|c| format!("{c:.2}")).unwrap_or_else(|| "none".into()),
            self.wall_seconds,
            limit(self.wall_limit),
            self.members_active,
            limit(self.members_limit),
        );
        if let Some(reason) = &self.exceeded {
            out.push_str(&format!(" · BUDGET EXCEEDED ({reason})"));
        }
        out
    }
}

/// The board view of a generation's budget, computed read-only from its stored state and its
/// members' session totals. `None` when the generation has no budget (written before HO-29) or the
/// row cannot be read.
pub fn budget_board(c: &Connection, value: &serde_json::Value, now: u64) -> Option<BudgetBoard> {
    #[derive(Deserialize)]
    struct Row {
        #[serde(default)]
        members: Vec<Member>,
        #[serde(default)]
        budget: Option<Budget>,
    }
    let row: Row = serde_json::from_value(value.clone()).ok()?;
    let budget = row.budget?;
    let state = State {
        root: String::new(),
        id: String::new(),
        lead: String::new(),
        status: "open".into(),
        messages_max: 0,
        wakeups_max: 0,
        messages_used: 0,
        wakeups_used: 0,
        members: row.members,
        budget: Some(budget.clone()),
    };
    let spend = generation_spend(c, &state, now).ok()?;
    let members_active = state.members.iter().filter(|m| m.active && m.role != "reviewer").count();
    Some(BudgetBoard {
        tokens_used: spend.tokens,
        tokens_limit: budget.max_tokens,
        cost_used: spend.cost,
        cost_limit: budget.max_cost,
        wall_seconds: spend.elapsed_seconds,
        wall_limit: budget.max_wall_seconds,
        members_active,
        members_limit: Some(budget.member_cap() as u64),
        exceeded: budget.exceeded.as_ref().map(|e| e.reason.clone()),
    })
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

/// HO-30: how independent a review is, from the model strings of the reviewer
/// and the task's author. `Unknown` when either model was not recorded; it is
/// never treated as independence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Independence {
    Different,
    SameModel,
    Unknown,
}

impl Independence {
    pub fn as_str(self) -> &'static str {
        match self {
            Independence::Different => "different",
            Independence::SameModel => "same_model",
            Independence::Unknown => "unknown",
        }
    }
}

/// Compare two `provider/model` strings (no variant: a variant is the same model).
pub(crate) fn independence(reviewer: Option<&str>, author: Option<&str>) -> Independence {
    match (reviewer, author) {
        (Some(reviewer), Some(author)) if reviewer == author => Independence::SameModel,
        (Some(_), Some(_)) => Independence::Different,
        _ => Independence::Unknown,
    }
}

/// HO-32: what to do with a review given its independence and the configured policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum IndependenceAction {
    Allow,
    Warn(String),
    Refuse(String),
}

/// HO-32: the policy. `enforce` refuses a same-model review only when the catalog really has
/// another model to staff the reviewer on; with no alternative it degrades to a warning with a
/// message (a small catalog must not lock review out entirely).
pub(crate) fn independence_action(
    mode: rally_config::schema::ReviewIndependence,
    independence: Independence,
    alternative_model_available: bool,
    reviewer_model: Option<&str>,
) -> IndependenceAction {
    use rally_config::schema::ReviewIndependence;
    if independence != Independence::SameModel {
        return IndependenceAction::Allow;
    }
    let model = reviewer_model.unwrap_or("the same model");
    match mode {
        ReviewIndependence::Off => IndependenceAction::Allow,
        ReviewIndependence::Warn => IndependenceAction::Warn(format!(
            "reviewer and author are both {model}; an independent model is the stronger check"
        )),
        ReviewIndependence::Enforce => {
            if alternative_model_available {
                IndependenceAction::Refuse(format!(
                    "reviewer and author are both {model}; staff the reviewer on another model"
                ))
            } else {
                IndependenceAction::Warn(format!(
                    "reviewer and author are both {model}, and no alternative model is available; review allowed with a warning"
                ))
            }
        }
    }
}

/// HO-30: whether a task row may move to `complete` under the review gate.
/// An approved review must also describe the task's current revision: any board
/// edit after the review makes it stale and needs a re-review.
pub(crate) fn review_allows_completion(task: &serde_json::Value) -> Result<(), String> {
    let review = task.get("review").filter(|review| !review.is_null());
    let status = review.and_then(|review| review.get("status")).and_then(serde_json::Value::as_str);
    match status {
        Some("approved") => {
            if let Some(reviewed) = review.and_then(|review| review.get("taskRevision")).and_then(serde_json::Value::as_u64) {
                let now = task.get("revision").and_then(serde_json::Value::as_u64).unwrap_or(0);
                if reviewed != now {
                    return Err(format!(
                        "TEAM_REVIEW_STALE: the task is at revision {now}, reviewed at {reviewed}; ask for a re-review before completing"
                    ));
                }
            }
            Ok(())
        }
        Some("waived") => Ok(()),
        Some(other) => Err(format!(
            "TEAM_REVIEW_REQUIRED: the latest review is {other:?}, not approved; complete needs an approved review or a recorded Lead waiver"
        )),
        None => Err(
            "TEAM_REVIEW_REQUIRED: complete needs an approved review or a recorded Lead waiver".into(),
        ),
    }
}

/// A queued message can outlive a crash that happened after team closure. Revalidate its trusted
/// envelope at promotion time so stale persisted inbox rows cannot wake a cancelled generation.
pub(crate) fn message_authorized(db: &rally_storage::Database, row: &crate::inbox::InboxRow) -> bool {    let Some(message) = row.payload.get("metadata").and_then(|m| m.get("teamMessage")) else {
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

#[cfg(test)]
mod budget_tests {
    use super::*;

    fn session(db: &rally_storage::Database, id: &str, input: u64, output: u64, cache_read: u64, cost: f64) {
        db.with(|c| {
            c.execute_batch(
                "INSERT OR IGNORE INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global', '/', 0, 0, '[]');",
            )?;
            c.execute(
                "INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated, \
                 cost, tokens_input, tokens_output, tokens_reasoning, tokens_cache_read, tokens_cache_write) \
                 VALUES (?1, 'global', 's', '/w', 'v', 0, 0, ?2, ?3, ?4, 0, ?5, 0)",
                rusqlite::params![id, cost, input, output, cache_read],
            )?;
            Ok(())
        })
        .unwrap();
    }

    fn member(id: &str, baseline_tokens: u64, baseline_cost: f64) -> Member {
        Member {
            session_id: id.into(),
            name: None,
            role: "teammate".into(),
            active: true,
            baseline_tokens,
            baseline_cost,
        }
    }

    fn generation(members: Vec<Member>, budget: Option<Budget>) -> State {
        State {
            root: "ses_root".into(),
            id: "team_1".into(),
            lead: "ses_root".into(),
            status: "open".into(),
            messages_max: MESSAGE_LIMIT,
            wakeups_max: WAKE_LIMIT,
            messages_used: 0,
            wakeups_used: 0,
            members,
            budget,
        }
    }

    /// Each dimension stops on its own, a disabled budget never stops, and the member cap can only
    /// lower the existing limit.
    #[test]
    fn budget_dimensions() {
        let spend = Spend { tokens: 100, cost: 0.5, elapsed_seconds: 10 };
        let budget = Budget::new(Some(100), Some(1.0), Some(60), None, 0);
        assert_eq!(budget.check(spend, 0).unwrap().reason, "tokens");
        let budget = Budget::new(Some(1_000), Some(0.5), Some(60), None, 0);
        assert_eq!(budget.check(spend, 0).unwrap().reason, "cost");
        let budget = Budget::new(Some(1_000), Some(1.0), Some(10), None, 0);
        assert_eq!(budget.check(spend, 0).unwrap().reason, "wall_seconds");
        let budget = Budget::new(Some(1_000), Some(1.0), Some(60), None, 0);
        assert_eq!(budget.check(spend, 0), None);
        let mut off = Budget::new(Some(1), Some(0.01), Some(1), None, 0);
        off.enabled = false;
        assert_eq!(off.check(spend, 0), None);
        // The budget's member cap is clamped to the existing membership limit.
        assert_eq!(Budget::new(None, None, None, Some(2), 0).member_cap(), 2);
        assert_eq!(Budget::new(None, None, None, Some(99), 0).member_cap(), MEMBER_LIMIT);
        assert_eq!(Budget::new(None, None, None, None, 0).member_cap(), MEMBER_LIMIT);
    }

    /// Spend is each member's growth over its admission baseline, summed once per session: the
    /// Lead's pre-team work is not charged, and a duplicate member entry is not counted twice.
    #[test]
    fn spend_is_the_growth_since_admission_counted_once() {
        let db = rally_storage::Database::memory().unwrap();
        session(&db, "ses_root", 900, 100, 0, 3.0);
        session(&db, "ses_child", 400, 0, 100, 1.0);
        let state = generation(
            vec![
                Member { baseline_tokens: 800, baseline_cost: 2.5, ..member("ses_root", 800, 2.5) },
                member("ses_child", 0, 0.0),
                member("ses_child", 0, 0.0),
            ],
            Some(Budget::new(Some(1_000), Some(5.0), Some(60), None, 0)),
        );
        let spend = db.with(|c| generation_spend(c, &state, 5_000).map_err(sql_error)).unwrap();
        // Root grew by 200 tokens / $0.5, child by 500 tokens / $1.0; the child is listed once.
        assert_eq!(spend.tokens, 700);
        assert!((spend.cost - 1.5).abs() < 1e-12);
        assert_eq!(spend.elapsed_seconds, 5);
    }

    /// A forked member starts from its own zero totals, so the prefix it can read from its parent
    /// is never counted a second time.
    #[test]
    fn a_fork_is_not_counted_with_its_parent_prefix() {
        let db = rally_storage::Database::memory().unwrap();
        session(&db, "ses_parent", 1_000, 0, 0, 2.0);
        // What `project_fork` writes: the child's totals start at zero.
        session(&db, "ses_fork", 0, 0, 0, 0.0);
        let state = generation(
            vec![
                member("ses_parent", 1_000, 2.0),
                member("ses_fork", 0, 0.0),
            ],
            Some(Budget::new(Some(1_000), Some(5.0), Some(60), None, 0)),
        );
        // The fork does 300 tokens of its own work.
        db.with(|c| {
            c.execute(
                "UPDATE session_v2 SET tokens_input = 300 WHERE id = 'ses_fork'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let spend = db.with(|c| generation_spend(c, &state, 1_000).map_err(sql_error)).unwrap();
        assert_eq!(spend.tokens, 300, "the parent prefix is not inherited by the fork");
    }

    /// The counter matches an independent sum of the usage rows: the projector writes
    /// `UsageRecorded` events into the session totals, and the hand sum of the same events is what
    /// `generation_spend` reports.
    #[test]
    fn spend_matches_an_independent_sum_of_usage_events() {
        use rally_schema::event::SessionEvent;
        use rally_schema::types::{CacheUsage, TokenUsage};
        use rally_storage::projector::Committing;

        let db = rally_storage::Database::memory().unwrap();
        db.with(|c| {
            c.execute_batch(
                "INSERT INTO project (id, worktree, time_created, time_updated, sandboxes) VALUES ('global','/',0,0,'[]');
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('ses_a','global','s','/a','v',0,0);
                 INSERT INTO session_v2 (id, project_id, slug, directory, version, time_created, time_updated) VALUES ('ses_b','global','s','/b','v',0,0);",
            )
        })
        .unwrap();
        let mut expected = (0u64, 0.0f64);
        for (id, session, tokens, cost) in [
            ("evt_1", "ses_a", TokenUsage { input: 100, output: 10, reasoning: 2, cache: CacheUsage { read: 30, write: 3 } }, 0.5),
            ("evt_2", "ses_b", TokenUsage { input: 7, ..Default::default() }, 0.1),
        ] {
            expected.0 += tokens.input + tokens.output + tokens.reasoning + tokens.cache.read + tokens.cache.write;
            expected.1 += cost;
            let event = SessionEvent::UsageRecorded {
                session_id: session.into(),
                source: "compaction".into(),
                cost,
                tokens,
                provider_id: Some("p".into()),
                model_id: Some("m".into()),
                credential_label: None,
            };
            db.commit_session_event(Committing { id, created: 1, metadata: None, event: &event, media: false, part_rows: false })
                .unwrap();
        }
        let state = generation(vec![member("ses_a", 0, 0.0), member("ses_b", 0, 0.0)], None);
        let spend = db.with(|c| generation_spend(c, &state, 0).map_err(sql_error)).unwrap();
        assert_eq!(spend.tokens, expected.0);
        assert!((spend.cost - expected.1).abs() < 1e-12);
    }

    /// Closing for a budget happens once: the second check gets no closure, so no second terminal
    /// event can be published.
    #[test]
    fn close_for_budget_is_idempotent() {
        let db = rally_storage::Database::memory().unwrap();
        let state = generation(vec![member("ses_root", 0, 0.0)], Some(Budget::new(Some(10), None, None, None, 0)));
        db.with(|c| admit(c, &state).map_err(sql_error)).unwrap();
        let exceeded = BudgetExceeded { reason: "tokens".into(), tokens: 11, cost: 0.0, elapsed_seconds: 1, at: 2 };
        let first = db.with(|c| close_for_budget(c, "ses_root", "team_1", exceeded.clone()).map_err(sql_error)).unwrap();
        let second = db.with(|c| close_for_budget(c, "ses_root", "team_1", exceeded).map_err(sql_error)).unwrap();
        assert!(first.is_some());
        assert!(first.unwrap().board_revision.is_some());
        assert!(second.is_none());
        let stored = db.with(|c| load(c, "ses_root", "team_1").map_err(sql_error)).unwrap().unwrap();
        assert_eq!(stored.status, "closed");
        assert_eq!(stored.budget.unwrap().exceeded.unwrap().reason, "tokens");
    }

    /// The board view reads used/limit from the stored state and the member sessions, without
    /// writing anything.
    #[test]
    fn board_view_reports_used_and_limit() {
        let db = rally_storage::Database::memory().unwrap();
        session(&db, "ses_root", 500, 0, 100, 1.0);
        let state = generation(vec![member("ses_root", 0, 0.0)], Some(Budget::new(Some(2_000), Some(5.0), Some(60), Some(2), 0)));
        let value = serde_json::to_value(&state).unwrap();
        let board = db.with(|c| Ok::<_, rusqlite::Error>(budget_board(c, &value, 30_000))).unwrap().unwrap();
        assert_eq!((board.tokens_used, board.tokens_limit), (600, Some(2_000)));
        assert_eq!((board.cost_used, board.cost_limit), (1.0, Some(5.0)));
        assert_eq!((board.wall_seconds, board.wall_limit), (30, Some(60)));
        assert_eq!((board.members_active, board.members_limit), (1, Some(2)));
        assert!(board.summary().contains("tokens 600/2000"));
        // No budget on an older generation: no board row.
        let old = serde_json::to_value(generation(vec![member("ses_root", 0, 0.0)], None)).unwrap();
        assert!(db.with(|c| Ok::<_, rusqlite::Error>(budget_board(c, &old, 0))).unwrap().is_none());
    }

    /// HO-30: only an approved review (of this revision) or a recorded waiver lets a task complete.
    #[test]
    fn completion_needs_an_approved_review_or_a_waiver() {
        let task = |review: serde_json::Value| serde_json::json!({"revision": 3, "review": review});
        assert!(review_allows_completion(&task(serde_json::Value::Null)).unwrap_err().contains("TEAM_REVIEW_REQUIRED"));
        assert!(review_allows_completion(&task(serde_json::json!({"status": "changes_requested"}))).unwrap_err().contains("TEAM_REVIEW_REQUIRED"));
        assert!(review_allows_completion(&task(serde_json::json!({"status": "approved", "taskRevision": 3}))).is_ok());
        assert!(review_allows_completion(&task(serde_json::json!({"status": "waived"}))).is_ok());
        assert!(review_allows_completion(&task(serde_json::json!({"status": "approved", "taskRevision": 2}))).unwrap_err().contains("TEAM_REVIEW_STALE"));
    }

    /// HO-30: a model that was not recorded is `Unknown`, never silently "independent".
    #[test]
    fn independence_is_unknown_never_assumed() {
        assert_eq!(independence(Some("p/a"), Some("p/a")), Independence::SameModel);
        assert_eq!(independence(Some("p/a"), Some("q/b")), Independence::Different);
        assert_eq!(independence(None, Some("p/a")), Independence::Unknown);
        assert_eq!(independence(Some("p/a"), None), Independence::Unknown);
        assert_eq!(Independence::SameModel.as_str(), "same_model");
    }

    /// HO-32: enforce refuses only when another model exists; otherwise it degrades with a message.
    #[test]
    fn independence_policy_matrix() {
        use rally_config::schema::ReviewIndependence as Mode;
        let same = Independence::SameModel;
        assert_eq!(independence_action(Mode::Off, same, true, Some("p/a")), IndependenceAction::Allow);
        assert!(
            matches!(independence_action(Mode::Warn, same, true, Some("p/a")), IndependenceAction::Warn(m) if m.contains("p/a"))
        );
        assert!(
            matches!(independence_action(Mode::Enforce, same, true, Some("p/a")), IndependenceAction::Refuse(m) if m.contains("another model"))
        );
        assert!(
            matches!(independence_action(Mode::Enforce, same, false, Some("p/a")), IndependenceAction::Warn(m) if m.contains("no alternative model"))
        );
        for mode in [Mode::Off, Mode::Warn, Mode::Enforce] {
            assert_eq!(independence_action(mode, Independence::Different, true, Some("p/a")), IndependenceAction::Allow);
            assert_eq!(independence_action(mode, Independence::Unknown, false, None), IndependenceAction::Allow);
        }
    }
}
