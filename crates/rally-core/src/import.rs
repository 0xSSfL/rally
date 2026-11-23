//! Importing chat history from other coding apps into rally's own database (`session.import`).
//!
//! Sources:
//!
//! * **opencode** — `~/.local/share/opencode/opencode.db`. Its schema is the one rally's database is a port of,
//!   so the import is a *structural* SQLite copy (`ATTACH … mode=ro` + `INSERT OR IGNORE … SELECT`) instead of a
//!   JSON re-parse: no field is reinterpreted and nothing is synthesized.
//! * **codex** — `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`, parsed into rally's own message shapes.
//! * **claude** — detected only. There is no parser yet, so it always reports why it cannot import.
//!
//! Two rules hold for every source:
//!
//! * The source is opened **read only** and never written to, not even to checkpoint its WAL.
//! * Credentials are never copied. `credential`, `account`, `account_state` and `control_account` hold secret
//!   material belonging to the other app; duplicating it would silently hand rally the user's API keys and
//!   account tokens. Only conversation content (projects, sessions, messages, parts, blobs) is imported.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use rally_schema::message::{Assistant, AssistantContent, AssistantTime, Created, Message};
use rally_schema::types::{FinishReason, ModelRef};
use rally_storage::Database;
use rally_util::Global;

/// The opencode app (`~/.local/share/opencode/opencode.db`).
pub const OPENCODE: &str = "opencode";
/// The codex app (`~/.codex/sessions`).
pub const CODEX: &str = "codex";
/// The claude app (`~/.claude/projects`).
pub const CLAUDE: &str = "claude";

/// Tables copied from an opencode database, in foreign-key order. `blob`/`blob_ref` carry the inline media of
/// messages; `event_sequence` carries each session's last committed sequence so new turns continue from it.
const COPY_ORDER: [&str; 8] = ["project", "blob", "workspace", "session_v2", "session_message", "session_part", "blob_ref", "event_sequence"];

/// Rows that belong to a session that is already in the destination are still "total" work, so a re-import reports
/// them as skipped rather than hiding them.
const SESSION_FILTER: &str = "session_id IN (SELECT id FROM main.session_v2)";

// ---------------------------------------------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------------------------------------------

/// One importable app. Every source is listed, present or not: the picker must never hide a source, it explains
/// why an unavailable one cannot be imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub sessions: usize,
    pub messages: usize,
    pub available: bool,
    pub reason: Option<String>,
}

/// What an import did, counted honestly: `skipped_*` are rows that were already present (or that the destination
/// rejected), never rows that were invented.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportOutcome {
    pub imported_sessions: usize,
    pub skipped_sessions: usize,
    pub imported_messages: usize,
    pub skipped_messages: usize,
    pub skipped_events: usize,
}

/// A row of the picker: the app, its path and its counts, or the reason it cannot be imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerRow {
    pub value: String,
    pub title: String,
    pub detail: String,
    pub disabled: bool,
}

impl SourceInfo {
    /// `58 sessions · 14,267 messages`
    pub fn summary(&self) -> String {
        format!("{} · {}", counted(self.sessions, "session", "sessions"), counted(self.messages, "message", "messages"))
    }
}

impl ImportOutcome {
    /// One line for a toast or the CLI. Skipped rows are rows that were already in the destination, so a second
    /// import reads as "0 imported, all of it already present" rather than as a failure.
    pub fn summary(&self, source: &str) -> String {
        let mut line = format!(
            "Imported {} and {} from {source}",
            counted(self.imported_sessions, "session", "sessions"),
            counted(self.imported_messages, "message", "messages")
        );
        let mut skipped = Vec::new();
        if self.skipped_sessions > 0 {
            skipped.push(counted(self.skipped_sessions, "session", "sessions"));
        }
        if self.skipped_messages > 0 {
            skipped.push(counted(self.skipped_messages, "message", "messages"));
        }
        if !skipped.is_empty() {
            line.push_str(&format!(" ({} already present)", skipped.join(" and ")));
        }
        if self.skipped_events > 0 {
            line.push_str(&format!(
                ", {} with no rally equivalent skipped",
                counted(self.skipped_events, "entry", "entries")
            ));
        }
        line
    }
}

/// The picker's rows. An unavailable source is still a row (with its reason) so the list is the same on every
/// machine; the caller must not act on a `disabled` row.
pub fn picker_rows(sources: &[SourceInfo]) -> Vec<PickerRow> {
    sources
        .iter()
        .map(|s| PickerRow {
            value: s.id.clone(),
            title: s.name.clone(),
            detail: match (&s.reason, s.available) {
                (Some(reason), false) => format!("{} — {reason}", abbreviate_home(&s.path)),
                _ => format!("{} — {}", abbreviate_home(&s.path), s.summary()),
            },
            disabled: !s.available,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------------------------------------------

/// Every known source, present or not.
pub fn detect_sources() -> Vec<SourceInfo> {
    detect_sources_in(&Global::resolve().home)
}

/// [`detect_sources`] against an explicit home, so tests never read the real one. XDG overrides are deliberately
/// ignored here: a source is defined by its documented location under the home directory.
pub fn detect_sources_in(home: &Path) -> Vec<SourceInfo> {
    let data = home.join(".local").join("share");
    vec![
        opencode_source(&data.join(OPENCODE).join("opencode.db")),
        codex_source(&home.join(".codex").join("sessions")),
        claude_source(&home.join(".claude").join("projects")),
    ]
}

fn source(id: &str, name: &str, path: PathBuf) -> SourceInfo {
    SourceInfo { id: id.into(), name: name.into(), path, sessions: 0, messages: 0, available: false, reason: None }
}

fn unavailable(mut s: SourceInfo, reason: impl Into<String>) -> SourceInfo {
    s.reason = Some(reason.into());
    s
}

fn opencode_source(path: &Path) -> SourceInfo {
    let mut s = source(OPENCODE, "opencode", path.to_path_buf());
    if !path.exists() {
        return unavailable(s, "not installed (no database)");
    }
    match count_opencode(path) {
        Err(e) => unavailable(s, format!("cannot read the database: {e}")),
        Ok((sessions, messages)) => {
            s.sessions = sessions;
            s.messages = messages;
            if sessions == 0 {
                unavailable(s, "no sessions in this database")
            } else {
                s.available = true;
                s
            }
        }
    }
}

fn codex_source(root: &Path) -> SourceInfo {
    let mut s = source(CODEX, "codex", root.to_path_buf());
    let files = jsonl_files(root);
    if files.is_empty() {
        return unavailable(s, "no sessions found");
    }
    s.sessions = files.len();
    // Counted by parsing, not by counting JSON lines: the picker must promise exactly what the import will
    // deliver, so harness blocks and non-message items are already excluded here.
    s.messages = files.iter().map(|f| parse_codex(f).map(|c| c.messages.len()).unwrap_or(0)).sum();
    s.available = true;
    s
}

fn claude_source(root: &Path) -> SourceInfo {
    let mut s = source(CLAUDE, "claude", root.to_path_buf());
    let files = jsonl_files(root);
    if files.is_empty() {
        return unavailable(s, "no transcripts found");
    }
    // Deliberately no speculative parser: the format has not been verified against a real transcript here.
    s.sessions = files.len();
    unavailable(s, "claude import is not supported yet")
}

// ---------------------------------------------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------------------------------------------

/// Import `source` (`opencode`, `codex`, `claude`) into the database at `dest`. This is the function the TUI
/// picker and `rally session import-app` both call.
pub fn import(source: &str, dest: &Path) -> anyhow::Result<ImportOutcome> {
    let sources = detect_sources();
    let Some(info) = sources.iter().find(|s| s.id == source) else {
        bail!("Unknown import source \"{source}\" (known sources: {OPENCODE}, {CODEX}, {CLAUDE})");
    };
    if !info.available {
        bail!(
            "Nothing to import from {source}: {}",
            info.reason.clone().unwrap_or_else(|| "no data found".into())
        );
    }
    import_from_path(&info.id, &info.path, dest)
}

/// [`import`] with an explicit source path, so callers (and tests) can point at any file or directory.
pub fn import_from_path(source: &str, from: &Path, dest: &Path) -> anyhow::Result<ImportOutcome> {
    if !from.exists() {
        bail!("Source not found: {}", from.display());
    }
    if same_file(from, dest) {
        bail!("Refusing to import {} into itself", from.display());
    }
    match source {
        OPENCODE => import_sqlite(from, dest),
        CODEX => import_codex(from, dest),
        CLAUDE => bail!("Importing claude transcripts is not supported yet"),
        other => bail!("Unknown import source \"{other}\" (known sources: {OPENCODE}, {CODEX}, {CLAUDE})"),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| rally_util::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

// ---------------------------------------------------------------------------------------------------------------
// opencode: structural SQLite copy
// ---------------------------------------------------------------------------------------------------------------

fn import_sqlite(from: &Path, dest: &Path) -> anyhow::Result<ImportOutcome> {
    let db = open_dest(dest)?;
    let uri = read_only_uri(from);
    db.with(|c| c.execute("ATTACH DATABASE ?1 AS src", params![uri]))?;
    let result = db.immediate(|c| copy(c));
    // Detach even when the copy failed, so the connection is left clean for the next caller.
    let _ = db.with(|c| c.execute_batch("DETACH DATABASE src"));
    result
}

fn copy(c: &Connection) -> anyhow::Result<ImportOutcome> {
    let mut out = ImportOutcome::default();
    let sessions_total = count(c, "src", "session_v2")?;
    let messages_total = count_where(c, "src", "session_message", SESSION_FILTER)?;
    let parts_total = count_where(c, "src", "session_part", SESSION_FILTER)?;
    let events_total = count(c, "src", "event")?;

    for table in COPY_ORDER {
        let filter = match table {
            "session_message" | "session_part" | "blob_ref" => Some(SESSION_FILTER),
            _ => None,
        };
        let inserted = copy_table(c, table, filter)?;
        match table {
            "session_v2" => {
                out.imported_sessions = inserted;
                out.skipped_sessions = sessions_total.saturating_sub(inserted);
            }
            "session_message" => {
                out.imported_messages = inserted;
                out.skipped_messages = messages_total.saturating_sub(inserted);
            }
            "session_part" => {
                // Part rows are message content; a skipped part is a skipped message fragment.
                out.skipped_messages += parts_total.saturating_sub(inserted);
            }
            _ => {}
        }
    }
    // The `event` table is the durable event log behind the projected rows; the projected transcript is what rally
    // reads, so those rows are not copied and are reported instead of silently dropped.
    out.skipped_events = events_total;
    Ok(out)
}

/// `INSERT OR IGNORE INTO main.<table> (cols) SELECT cols FROM src.<table>` over the columns both sides share.
/// The schemas are expected to match; intersecting the column lists keeps an older source from failing the whole
/// import over a column that was added later.
fn copy_table(c: &Connection, table: &str, filter: Option<&str>) -> rusqlite::Result<usize> {
    let dest_cols = columns(c, "main", table)?;
    let src_cols: BTreeSet<String> = columns(c, "src", table)?.into_iter().collect();
    let cols: Vec<String> = dest_cols.into_iter().filter(|col| src_cols.contains(col)).collect();
    if cols.is_empty() {
        return Ok(0);
    }
    let list = cols.iter().map(|col| format!("\"{col}\"")).collect::<Vec<_>>().join(", ");
    let where_ = filter.map(|f| format!(" WHERE {f}")).unwrap_or_default();
    if table == "event_sequence" {
        // A session that already exists keeps the larger sequence, so new turns never reuse one. The `WHERE true`
        // is required: after a SELECT, SQLite cannot tell `ON CONFLICT` from a join constraint otherwise.
        c.execute(
            &format!(
                "INSERT INTO main.\"event_sequence\" ({list}) SELECT {list} FROM src.\"event_sequence\"{where_} \
                 WHERE true ON CONFLICT(aggregate_id) DO UPDATE SET seq = max(seq, excluded.seq)"
            ),
            [],
        )?;
        return Ok(c.changes() as usize);
    }
    c.execute(
        &format!("INSERT OR IGNORE INTO main.\"{table}\" ({list}) SELECT {list} FROM src.\"{table}\"{where_}"),
        [],
    )?;
    Ok(c.changes() as usize)
}

fn columns(c: &Connection, schema: &str, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = c.prepare(&format!("PRAGMA {schema}.table_info(\"{table}\")"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    rows.collect()
}

fn count(c: &Connection, schema: &str, table: &str) -> rusqlite::Result<usize> {
    count_where(c, schema, table, "")
}

fn count_where(c: &Connection, schema: &str, table: &str, filter: &str) -> rusqlite::Result<usize> {
    if columns(c, schema, table)?.is_empty() {
        return Ok(0);
    }
    let where_ = if filter.is_empty() { String::new() } else { format!(" WHERE {filter}") };
    c.query_row(&format!("SELECT COUNT(*) FROM {schema}.\"{table}\"{where_}"), [], |r| r.get::<_, i64>(0))
        .map(|n| n as usize)
}

fn count_opencode(path: &Path) -> anyhow::Result<(usize, usize)> {
    let c = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI)
        .with_context(|| format!("cannot open {}", path.display()))?;
    let sessions = c.query_row("SELECT COUNT(*) FROM session_v2", [], |r| r.get::<_, i64>(0))? as usize;
    let messages = c.query_row("SELECT COUNT(*) FROM session_message", [], |r| r.get::<_, i64>(0))? as usize;
    Ok((sessions, messages))
}

/// `file:<path>?mode=ro`: read only, and the `-wal` sidecar is read when present so committed-but-uncheckpointed
/// rows are visible. SQLite only treats the name as a URI when it starts with `file:`.
fn read_only_uri(path: &Path) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    // Keep the separators a path needs (`/`, `\`, `.`, `-`, `_`, `~`) and the Windows drive colon.
    const PATH: &AsciiSet = &NON_ALPHANUMERIC.remove(b'/').remove(b'\\').remove(b'.').remove(b'-').remove(b'_').remove(b'~').remove(b':');
    let absolute = rally_util::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    format!("file:{}?mode=ro", utf8_percent_encode(&absolute.to_string_lossy(), PATH))
}

/// Open the destination database. `data_dir` is where `Database::open` looks for a legacy `auth.json`; a directory
/// that never holds one is passed so opening the database can never copy credentials in.
fn open_dest(dest: &Path) -> anyhow::Result<Database> {
    let guard = dest.parent().map(|p| p.join(".rally-import")).unwrap_or_else(|| PathBuf::from(".rally-import"));
    Database::open(dest, &guard).with_context(|| format!("Cannot open the rally database at {}", dest.display()))
}

// ---------------------------------------------------------------------------------------------------------------
// codex: JSONL transcripts
// ---------------------------------------------------------------------------------------------------------------

/// One parsed codex transcript.
struct CodexSession {
    id: String,
    directory: String,
    title: String,
    model: ModelRef,
    created: u64,
    updated: u64,
    messages: Vec<Message>,
    /// `response_item` entries that carry content but have no rally message shape (reasoning, tool calls and
    /// their outputs, subagent messages). Structural lines (session metadata, turn context, token counts,
    /// compaction markers) are not content and are not counted.
    skipped: usize,
}

fn import_codex(from: &Path, dest: &Path) -> anyhow::Result<ImportOutcome> {
    let files = if from.is_file() { vec![from.to_path_buf()] } else { jsonl_files(from) };
    let db = open_dest(dest)?;
    let mut out = ImportOutcome::default();
    for file in files {
        let session = match parse_codex(&file) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(path = %file.display(), error = %e, "skipped an unreadable codex transcript");
                out.skipped_sessions += 1;
                continue;
            }
        };
        out.skipped_events += session.skipped;
        if session.messages.is_empty() || session.directory.is_empty() {
            out.skipped_sessions += 1;
            continue;
        }
        let total = session.messages.len();
        let imported = write_codex_session(&db, &session)?;
        if imported == 0 {
            out.skipped_sessions += 1;
            out.skipped_messages += total;
        } else {
            out.imported_sessions += 1;
            out.imported_messages += imported;
            out.skipped_messages += total.saturating_sub(imported);
        }
    }
    Ok(out)
}

fn parse_codex(file: &Path) -> anyhow::Result<CodexSession> {
    let handle = std::fs::File::open(file).with_context(|| format!("cannot read {}", file.display()))?;
    let mut id = String::new();
    let mut directory = String::new();
    let mut provider = String::new();
    let mut model_id = String::new();
    let mut first = 0u64;
    let mut last = 0u64;
    let mut messages: Vec<Message> = Vec::new();
    let mut title: Option<String> = None;
    let mut skipped = 0usize;

    for line in BufReader::new(handle).lines() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(entry) = serde_json::from_str::<Value>(line) else { continue };
        let at = entry.get("timestamp").and_then(Value::as_str).and_then(parse_time).unwrap_or(0);
        if first == 0 {
            first = at;
        }
        last = last.max(at);
        let kind = entry.get("type").and_then(Value::as_str).unwrap_or_default();
        let payload = entry.get("payload").unwrap_or(&Value::Null);
        match kind {
            "session_meta" => {
                id = string(payload, "session_id").or_else(|| string(payload, "id")).unwrap_or_default();
                directory = string(payload, "cwd").unwrap_or_default();
                provider = string(payload, "model_provider").unwrap_or_default();
            }
            "turn_context" => {
                if let Some(m) = string(payload, "model") {
                    model_id = m;
                }
                if directory.is_empty()
                    && let Some(cwd) = string(payload, "cwd")
                {
                    directory = cwd;
                }
            }
            "response_item" => {
                let item = payload.get("type").and_then(Value::as_str).unwrap_or_default();
                if item != "message" {
                    skipped += 1;
                    continue;
                }
                let role = payload.get("role").and_then(Value::as_str).unwrap_or_default();
                let Some(text) = message_text(payload) else {
                    skipped += 1;
                    continue;
                };
                let msg = match role {
                    "user" => {
                        // Codex wraps harness context in XML blocks; they are not the user's chat.
                        if is_harness_context(&text) {
                            skipped += 1;
                            continue;
                        }
                        title.get_or_insert_with(|| title_of(&text));
                        Message::User {
                            id: message_id(&id, messages.len()),
                            metadata: None,
                            time: Created { created: at },
                            text,
                            files: None,
                            agents: None,
                            skills: None,
                        }
                    }
                    "assistant" => Message::Assistant(Box::new(Assistant {
                        id: message_id(&id, messages.len()),
                        metadata: None,
                        time: AssistantTime { created: at, first_token: None, streamed: None, completed: Some(at) },
                        agent: "build".into(),
                        model: ModelRef { id: model_id.clone(), provider_id: provider.clone(), variant: None },
                        content: vec![AssistantContent::Text { text, native: None }],
                        snapshot: None,
                        finish: Some(FinishReason::Stop),
                        raw_finish: None,
                        native: None,
                        cost: None,
                        tokens: None,
                        error: None,
                        retry: None,
                    })),
                    _ => {
                        skipped += 1;
                        continue;
                    }
                };
                messages.push(msg);
            }
            _ => {}
        }
    }

    if id.is_empty() {
        // The file name carries the session id (`rollout-<ts>-<uuid>.jsonl`); fall back to the path so the import
        // is still idempotent.
        id = file.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
    }
    if model_id.is_empty() {
        model_id = "unknown".into();
    }
    if provider.is_empty() {
        provider = CODEX.into();
    }
    Ok(CodexSession {
        id: format!("ses_{}", id.replace('-', "")),
        directory,
        title: title.unwrap_or_else(|| "Codex session".into()),
        model: ModelRef { id: model_id, provider_id: provider, variant: None },
        created: first,
        updated: last.max(first),
        messages,
        skipped,
    })
}

fn write_codex_session(db: &Database, s: &CodexSession) -> anyhow::Result<usize> {
    db.immediate(|c| {
        let project = project_row(c, &s.directory)?;
        let slug = s.id.trim_start_matches("ses_").chars().take(12).collect::<String>();
        c.execute(
            "INSERT INTO session_v2 (id, project_id, slug, directory, title, version, agent, model, time_created, \
             time_updated, resume_attempts) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'build', ?7, ?8, ?9, 0) \
             ON CONFLICT(id) DO NOTHING",
            params![
                s.id,
                project,
                slug,
                s.directory,
                s.title,
                CODEX,
                serde_json::to_string(&s.model).unwrap_or_default(),
                s.created as i64,
                s.updated as i64
            ],
        )?;
        if c.changes() == 0 {
            return Ok(0);
        }
        let mut imported = 0usize;
        for (seq, m) in s.messages.iter().enumerate() {
            let (kind, data) = row(m);
            let at = m.created() as i64;
            c.execute(
                "INSERT OR IGNORE INTO session_message (id, session_id, type, seq, time_created, time_updated, data) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![m.id(), s.id, kind, seq as i64, at, at, data],
            )?;
            imported += c.changes() as usize;
        }
        c.execute(
            "INSERT INTO event_sequence (aggregate_id, seq, owner_id) VALUES (?1, ?2, NULL) \
             ON CONFLICT(aggregate_id) DO UPDATE SET seq = max(seq, excluded.seq)",
            params![s.id, s.messages.len() as i64 - 1],
        )?;
        Ok(imported)
    })
}

/// The project a directory belongs to: an existing row wins (rally names a repository by its root commit), else a
/// stable id derived from the directory, matching the fallback rally uses for directories without version control.
fn project_row(c: &Connection, directory: &str) -> rusqlite::Result<String> {
    let worktree = rally_util::fs::canonicalize(Path::new(directory))
        .unwrap_or_else(|_| PathBuf::from(directory))
        .display()
        .to_string();
    if let Some(id) = c.query_row("SELECT id FROM project WHERE worktree = ?", [&worktree], |r| r.get::<_, String>(0)).optional()? {
        return Ok(id);
    }
    let id = rally_util::hash::fast(format!("directory:{worktree}"));
    let name = Path::new(&worktree).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let now = rally_schema::id::now_ms() as i64;
    c.execute(
        "INSERT OR IGNORE INTO project (id, worktree, name, sandboxes, time_created, time_updated, time_active) \
         VALUES (?1, ?2, ?3, '[]', ?4, ?4, 0)",
        params![id, worktree, name, now],
    )?;
    Ok(id)
}

/// `(type, data)` of a stored `session_message` row: the encoded message minus `id` and `type`, exactly what
/// [`Message::to_row_data`] writes.
fn row(m: &Message) -> (String, String) {
    let mut v = serde_json::to_value(m).expect("a message serializes");
    let kind = v.get("type").and_then(Value::as_str).unwrap_or_default().to_string();
    if let Value::Object(o) = &mut v {
        o.shift_remove("id");
        o.shift_remove("type");
    }
    (kind, v.to_string())
}

fn message_id(session: &str, index: usize) -> String {
    let digest = rally_util::hash::fast(format!("codex:{session}:{index}"));
    format!("msg_{}", &digest[..24])
}

/// The text of a codex `message` payload: `input_text` for the user, `output_text` for the assistant.
fn message_text(payload: &Value) -> Option<String> {
    let items = payload.get("content")?.as_array()?;
    let mut parts: Vec<&str> = Vec::new();
    for item in items {
        let kind = item.get("type").and_then(Value::as_str).unwrap_or_default();
        if matches!(kind, "input_text" | "output_text" | "text")
            && let Some(text) = item.get("text").and_then(Value::as_str)
            && !text.trim().is_empty()
        {
            parts.push(text);
        }
    }
    if parts.is_empty() { None } else { Some(parts.join("\n\n")) }
}

/// Harness scaffolding that codex injects as a `user` message but that is not the user's chat: the environment
/// context XML block, an app page opener, and the `# AGENTS.md instructions for <dir>` block that carries a
/// repository's guidelines into the model's context.
fn is_harness_context(text: &str) -> bool {
    let t = text.trim_start();
    t.starts_with("<environment_context>")
        || t.starts_with("<external_codex_apps_open_page>")
        || t.starts_with("# AGENTS.md instructions for ")
}

fn title_of(text: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= 80 {
        flat
    } else {
        format!("{}…", flat.chars().take(79).collect::<String>())
    }
}

/// Lines that carry a `message` payload: the picker's count for a source, computed without decoding every entry.
fn parse_time(s: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis().max(0) as u64)
}

fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------------------------------------------

fn jsonl_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "jsonl") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn abbreviate_home(path: &Path) -> String {
    let home = rally_util::global::os_home();
    let text = path.display().to_string();
    match text.strip_prefix(&format!("{}/", home.display())) {
        Some(rest) => format!("~/{rest}"),
        None => text,
    }
}

fn counted(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{} {many}", thousands(n)) }
}

fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_opencode(dir: &Path) -> PathBuf {
        let src = dir.join("opencode.db");
        let db = Database::open(&src, dir).unwrap();
        db.immediate(|c| {
            c.execute(
                "INSERT INTO project (id, worktree, name, sandboxes, time_created, time_updated, time_active) \
                 VALUES ('prj_one', '/work/one', 'one', '[]', 1, 1, 0)",
                [],
            )?;
            for (i, session) in ["ses_a", "ses_b"].iter().enumerate() {
                c.execute(
                    "INSERT INTO session_v2 (id, project_id, slug, directory, title, version, time_created, time_updated) \
                     VALUES (?1, 'prj_one', ?1, '/work/one', ?2, '2.2.0', ?3, ?3)",
                    params![session, format!("title {i}"), i as i64 + 1],
                )?;
            }
            c.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) \
                 VALUES ('msg_1', 'ses_a', 'user', 1, 1, 1, '{\"time\":{\"created\":1},\"text\":\"hello\"}')",
                [],
            )?;
            c.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) \
                 VALUES ('msg_2', 'ses_a', 'user', 2, 2, 2, '{\"time\":{\"created\":2},\"text\":\"again\"}')",
                [],
            )?;
            c.execute(
                "INSERT INTO session_message (id, session_id, type, seq, time_created, time_updated, data) \
                 VALUES ('msg_3', 'ses_b', 'user', 1, 3, 3, '{\"time\":{\"created\":3},\"text\":\"second\"}')",
                [],
            )?;
            // A secret that must never travel between apps.
            c.execute(
                "INSERT INTO credential (id, label, value, time_created, time_updated) \
                 VALUES ('cred_secret', 'default', '{\"type\":\"key\",\"key\":\"sk-live\"}', 1, 1)",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        src
    }

    fn count_dest(db: &Path, table: &str) -> usize {
        let c = Connection::open(db).unwrap();
        c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).unwrap() as usize
    }

    #[test]
    fn imports_sessions_and_messages_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let src = seed_opencode(dir.path());
        let dest = dir.path().join("rally").join("opencode.db");

        let first = import_from_path(OPENCODE, &src, &dest).unwrap();
        assert_eq!(first.imported_sessions, 2);
        assert_eq!(first.skipped_sessions, 0);
        assert_eq!(first.imported_messages, 3);
        assert_eq!(first.skipped_messages, 0);
        assert_eq!(count_dest(&dest, "session_v2"), 2);
        assert_eq!(count_dest(&dest, "session_message"), 3);

        let second = import_from_path(OPENCODE, &src, &dest).unwrap();
        assert_eq!((second.imported_sessions, second.skipped_sessions), (0, 2));
        assert_eq!((second.imported_messages, second.skipped_messages), (0, 3));
        assert_eq!(count_dest(&dest, "session_v2"), 2);
    }

    /// Row counts read the way the importer reads: read only, so this never becomes the write the test forbids.
    fn source_counts(path: &Path) -> (i64, i64) {
        let c = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let sessions = c.query_row("SELECT COUNT(*) FROM session_v2", [], |r| r.get::<_, i64>(0)).unwrap();
        let messages = c.query_row("SELECT COUNT(*) FROM session_message", [], |r| r.get::<_, i64>(0)).unwrap();
        (sessions, messages)
    }

    /// `opencode.db` → `opencode.db-wal` (SQLite appends the suffix; it is not an extension swap).
    fn sidecar(path: &Path, suffix: &str) -> PathBuf {
        PathBuf::from(format!("{}{suffix}", path.display()))
    }

    #[test]
    fn the_source_database_is_never_modified() {
        let dir = tempfile::tempdir().unwrap();
        let src = seed_opencode(dir.path());

        // Keep a writer alive with rows that are committed but not checkpointed: exactly the state the opencode app
        // leaves its database in, and the reason the source must be read through its WAL.
        let writer = Connection::open(&src).unwrap();
        writer.execute_batch("PRAGMA wal_autocheckpoint = 0").unwrap();
        writer
            .execute(
                "INSERT INTO session_v2 (id, project_id, slug, directory, title, version, time_created, time_updated) \
                 VALUES ('ses_wal', 'prj_one', 'ses_wal', '/work/one', 'only in the wal', '2.2.0', 9, 9)",
                [],
            )
            .unwrap();

        let wal = sidecar(&src, "-wal");
        let before = std::fs::read(&src).unwrap();
        let before_counts = source_counts(&src);
        let before_wal = std::fs::read(&wal).ok().filter(|b| !b.is_empty());
        assert!(before_wal.is_some(), "the fixture must leave rows in the WAL");
        // Two seeded sessions plus the one only the WAL holds.
        assert_eq!(before_counts, (3, 3), "the fixture must be readable through its WAL");

        let dest = dir.path().join("dest").join("opencode.db");
        let outcome = import_from_path(OPENCODE, &src, &dest).unwrap();

        // The guarantee: the user's database is byte-for-byte identical, and it still holds the same rows. The second
        // check is not redundant — a write that happens to restore the file's bytes would still be caught here.
        assert_eq!(std::fs::read(&src).unwrap(), before, "the source database changed");
        assert_eq!(source_counts(&src), before_counts, "the source's rows changed");

        // SQLite creates `-shm`/`-wal` next to *any* WAL database it opens, even with `mode=ro`, so their appearance
        // is library behaviour and not a modification of the user's data. What must hold is that a WAL that was
        // already there keeps its contents: a write could otherwise hide in it while the main file stayed equal.
        if let Some(before_wal) = before_wal {
            assert_eq!(std::fs::read(&wal).ok().filter(|b| !b.is_empty()), Some(before_wal), "the source WAL's contents changed");
        }

        // The WAL row was imported, which is only possible if the source was read through it.
        assert_eq!(outcome.imported_sessions, 3);
        assert_eq!(count_dest(&dest, "session_v2"), 3);
        drop(writer);
    }

    #[test]
    fn credentials_are_never_copied() {
        let dir = tempfile::tempdir().unwrap();
        let src = seed_opencode(dir.path());
        assert_eq!(count_dest(&src, "credential"), 1);
        let dest = dir.path().join("dest").join("opencode.db");
        import_from_path(OPENCODE, &src, &dest).unwrap();
        assert_eq!(count_dest(&dest, "credential"), 0, "credentials must not be duplicated");
        assert_eq!(count_dest(&dest, "account"), 0);
    }

    #[test]
    fn the_summary_states_what_was_imported_and_what_was_already_there() {
        let first = ImportOutcome {
            imported_sessions: 58,
            skipped_sessions: 0,
            imported_messages: 14_267,
            skipped_messages: 0,
            skipped_events: 0,
        };
        assert_eq!(first.summary("opencode"), "Imported 58 sessions and 14,267 messages from opencode");

        let again = ImportOutcome { imported_sessions: 0, skipped_sessions: 58, imported_messages: 0, skipped_messages: 14_267, ..Default::default() };
        assert_eq!(
            again.summary("opencode"),
            "Imported 0 sessions and 0 messages from opencode (58 sessions and 14,267 messages already present)"
        );

        let one = ImportOutcome { imported_sessions: 1, imported_messages: 2, skipped_events: 1, ..Default::default() };
        assert_eq!(one.summary("codex"), "Imported 1 session and 2 messages from codex, 1 entry with no rally equivalent skipped");
    }

    #[test]
    fn a_missing_source_is_a_clean_error() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("dest.db");
        let err = import_from_path(OPENCODE, &dir.path().join("nope.db"), &dest).unwrap_err().to_string();
        assert!(err.contains("Source not found"), "{err}");
        let err = import("nope", &dest).unwrap_err().to_string();
        assert!(err.contains("Unknown import source"), "{err}");
    }

    #[test]
    fn importing_into_itself_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let src = seed_opencode(dir.path());
        let err = import_from_path(OPENCODE, &src, &src).unwrap_err().to_string();
        assert!(err.contains("itself"), "{err}");
    }

    #[test]
    fn picker_rows_show_counts_and_disable_unavailable_sources() {
        let sources = vec![
            SourceInfo {
                id: OPENCODE.into(),
                name: "opencode".into(),
                path: PathBuf::from("/home/u/.local/share/opencode/opencode.db"),
                sessions: 58,
                messages: 14267,
                available: true,
                reason: None,
            },
            SourceInfo {
                id: CLAUDE.into(),
                name: "claude".into(),
                path: PathBuf::from("/home/u/.claude/projects"),
                sessions: 0,
                messages: 0,
                available: false,
                reason: Some("no transcripts found".into()),
            },
        ];
        let rows = picker_rows(&sources);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "opencode");
        assert!(rows[0].detail.ends_with("58 sessions · 14,267 messages"), "{}", rows[0].detail);
        assert!(!rows[0].disabled);
        assert!(rows[1].disabled);
        assert!(rows[1].detail.ends_with("no transcripts found"), "{}", rows[1].detail);
    }

    #[test]
    fn absent_sources_are_listed_with_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let sources = detect_sources_in(dir.path());
        assert_eq!(sources.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec![OPENCODE, CODEX, CLAUDE]);
        for s in &sources {
            assert!(!s.available, "{} should be unavailable", s.id);
            assert!(s.reason.is_some(), "{} has no reason", s.id);
        }
    }

    #[test]
    fn a_codex_transcript_imports_its_title_directory_and_messages() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("sessions").join("2026").join("01").join("02");
        std::fs::create_dir_all(&src).unwrap();
        let file = src.join("rollout-2026-01-02T03-04-05-abc.jsonl");
        let lines = [
            r#"{"timestamp":"2026-01-02T03:04:05.000Z","type":"session_meta","payload":{"session_id":"abc","cwd":"/work/proj","model_provider":"openai"}}"#,
            r#"{"timestamp":"2026-01-02T03:04:06.000Z","type":"turn_context","payload":{"model":"gpt-6"}}"#,
            r#"{"timestamp":"2026-01-02T03:04:07.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>\n<cwd>/work/proj</cwd>\n</environment_context>"}]}}"#,
            r##"{"timestamp":"2026-01-02T03:04:07.500Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for /work/proj\n\n<INSTRUCTIONS>\nBe terse.\n</INSTRUCTIONS>"}]}}"##,
            r#"{"timestamp":"2026-01-02T03:04:08.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Fix the parser"}]}}"#,
            r#"{"timestamp":"2026-01-02T03:04:09.000Z","type":"response_item","payload":{"type":"reasoning","summary":[]}}"#,
            r#"{"timestamp":"2026-01-02T03:04:10.000Z","type":"response_item","payload":{"type":"function_call","name":"exec","arguments":"{}"}}"#,
            r#"{"timestamp":"2026-01-02T03:04:11.000Z","type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Done."}]}}"#,
        ];
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let dest = dir.path().join("dest").join("opencode.db");

        // The picker promises what the import delivers: detection counts by parsing, so harness blocks are
        // already excluded from the row the user sees.
        let detected = codex_source(&dir.path().join("sessions"));
        assert_eq!((detected.sessions, detected.messages), (1, 2), "detection must not promise harness blocks");

        let outcome = import_from_path(CODEX, &dir.path().join("sessions"), &dest).unwrap();
        assert_eq!(outcome.imported_sessions, 1);
        assert_eq!(outcome.imported_messages, 2);
        assert_eq!(outcome.skipped_events, 4, "the environment block, the AGENTS.md block, the reasoning item and the tool call");

        let c = Connection::open(&dest).unwrap();
        let (title, directory): (String, String) =
            c.query_row("SELECT title, directory FROM session_v2", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(title, "Fix the parser");
        assert_eq!(directory, "/work/proj");
        let kinds: Vec<String> =
            c.prepare("SELECT type FROM session_message ORDER BY seq").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(kinds, vec!["user", "assistant"]);
        // Every stored row decodes through rally's own reader, so the transcript renders.
        for (id, kind, data) in c
            .prepare("SELECT id, type, data FROM session_message")
            .unwrap()
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .unwrap()
            .map(Result::unwrap)
        {
            assert!(Message::from_row(&id, &kind, &data).is_ok(), "{kind} row does not decode");
        }

        let again = import_from_path(CODEX, &dir.path().join("sessions"), &dest).unwrap();
        assert_eq!((again.imported_sessions, again.skipped_sessions), (0, 1));
        assert_eq!(count_dest(&dest, "session_message"), 2);
    }
}
