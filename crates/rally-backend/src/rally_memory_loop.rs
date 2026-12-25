//! The memory/Obsidian learning loop (opt-in, control machine only).
//!
//! Settings → Memory used to be localStorage preferences plus a read-only
//! vault check: no retrieval, no queue, and per-environment toggles nothing
//! enforced. This module is the server side that makes those toggles real:
//!
//! * **Config** (`memory.json` in rally's config dir) is the authority.
//!   Retrieval, reviewed write-back, lesson capture and per-environment
//!   access all default **off**; a client cannot grant itself access by
//!   flipping a local preference.
//! * **Retrieval** is ranked (BM25 over jailed notes, title/heading/tag/path
//!   boosts, phrase boost, recency decay) and excerpt-capped. There is no
//!   bulk-export route and the vault is never copied to an environment —
//!   a remote session gets answers through the control proxy, not files.
//! * **Write-back is a reviewed queue** (`memory-queue.json` in rally's
//!   state dir). Agents propose; only an owner approve writes, jailed to
//!   the vault, append-only for existing notes, with a base-hash conflict
//!   check so a note changed since the proposal is never silently merged.
//! * **Lesson capture** at session end feeds the same queue, deduped and
//!   secret-screened, and is a no-op (not an error) while opt-ins are off.
//! * **Decay/conflict:** retrieval recency decays with a configurable
//!   half-life, `status: superseded|rejected` notes are excluded by
//!   default, pending proposals expire, and overlapping proposals are
//!   flagged so approving one over another is an explicit owner choice.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};

use axum::http::StatusCode;
use rally_server::{
    ApiError, MemoryConfig, MemoryDecisionRequest, MemoryHit, MemoryProposal,
    MemoryProposalInput, MemoryQueue, MemorySearchRequest, MemorySearchResult,
    MemorySessionEndRequest, MemorySessionEndResult,
};
use serde::{Deserialize, Serialize};

const CONFIG_FILE: &str = "memory.json";
const QUEUE_FILE: &str = "memory-queue.json";
const MACHINES_FILE: &str = "machines.json";
/// Retrieval scan caps: a vault is the owner's, but an answer must stay
/// bounded in time, memory and what leaves the control machine.
const MAX_NOTES_SCANNED: usize = 5_000;
const MAX_NOTE_BYTES: u64 = 256 * 1024;
const MAX_HITS: u32 = 20;
const EXCERPT_CHARS: usize = 280;
const MAX_TITLE_CHARS: usize = 200;
const MAX_BODY_CHARS: usize = 8_000;
const MAX_LESSONS_PER_SESSION: usize = 5;
const DAY_MS: i64 = 86_400_000;

/// Where the loop persists: config (owner preferences) and state (queue),
/// both rally-owned directories on the control machine.
#[derive(Clone, Debug)]
pub struct MemoryDirs {
    pub config: PathBuf,
    pub state: PathBuf,
}

impl MemoryDirs {
    pub fn resolve() -> Self {
        let global = rally_util::Global::resolve();
        Self { config: global.config, state: global.state }
    }
}

fn failed(message: impl Into<String>) -> ApiError {
    ApiError::Typed {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        body: serde_json::json!({ "_tag": "MemoryFailed", "message": message.into() }),
    }
}

fn conflict(message: impl Into<String>) -> ApiError {
    ApiError::Typed {
        status: StatusCode::CONFLICT,
        body: serde_json::json!({ "_tag": "MemoryConflict", "message": message.into() }),
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Deterministic content hash for dedupe / base-hash conflict checks.
/// Not a security primitive — it only answers "did this text change?".
fn content_hash(text: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn write_atomic(dir: &Path, file: &str, text: &str) -> Result<(), ApiError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| failed(format!("Could not create {}: {e}", dir.display())))?;
    let path = dir.join(file);
    let tmp = dir.join(format!(".{file}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)
        .map_err(|e| failed(format!("Could not write {}: {e}", tmp.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        failed(format!("Could not write {}: {e}", path.display()))
    })
}

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

fn clamp_config(mut config: MemoryConfig) -> MemoryConfig {
    config.vault_path = config.vault_path.trim().to_string();
    config.decay_half_life_days = config.decay_half_life_days.clamp(7, 730);
    config.proposal_ttl_days = config.proposal_ttl_days.clamp(1, 180);
    config.environment_access.retain(|_, enabled| *enabled);
    config
}

pub fn load_config(dirs: &MemoryDirs) -> Result<MemoryConfig, ApiError> {
    let path = dirs.config.join(CONFIG_FILE);
    if !path.exists() {
        return Ok(MemoryConfig::default());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| failed(format!("Could not read {}: {e}", path.display())))?;
    let config: MemoryConfig = serde_json::from_str(&text).map_err(|e| {
        failed(format!("{} is not valid JSON ({e}); memory stays off until it is fixed", path.display()))
    })?;
    Ok(clamp_config(config))
}

pub fn save_config(dirs: &MemoryDirs, config: MemoryConfig) -> Result<MemoryConfig, ApiError> {
    let config = clamp_config(config);
    if !config.vault_path.is_empty() && !Path::new(&config.vault_path).is_absolute() {
        return Err(ApiError::invalid_request(
            "Vault path must be an absolute path on this (control) PC.",
        ));
    }
    let text = serde_json::to_string_pretty(&config)
        .map_err(|e| failed(format!("Could not encode memory config: {e}")))?;
    write_atomic(&dirs.config, CONFIG_FILE, &format!("{text}\n"))?;
    Ok(config)
}

/// Saved environment names from `machines.json` (the same table
/// `rally_environments` manages). An id that is not a saved environment
/// can never be granted memory access, even if config claims otherwise.
fn saved_environment_names(config_dir: &Path) -> HashSet<String> {
    let Ok(text) = std::fs::read_to_string(config_dir.join(MACHINES_FILE)) else {
        return HashSet::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return HashSet::new();
    };
    value
        .get("machines")
        .and_then(|m| m.as_array())
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.get("name").and_then(|n| n.as_str()))
                .map(|name| name.to_ascii_lowercase())
                .collect()
        })
        .unwrap_or_default()
}

/// Per-environment enforcement, server-side. `local`/absent is the control
/// machine itself; anything else needs an explicit owner grant **and** a
/// saved environment of that name. Returns the canonical id to record.
fn authorize_environment(
    dirs: &MemoryDirs,
    config: &MemoryConfig,
    environment_id: Option<&str>,
) -> Result<Option<String>, ApiError> {
    let Some(id) = environment_id.map(str::trim).filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    if id.eq_ignore_ascii_case("local") {
        return Ok(None);
    }
    let granted = config
        .environment_access
        .iter()
        .any(|(name, enabled)| *enabled && name.eq_ignore_ascii_case(id));
    if !granted || !saved_environment_names(&dirs.config).contains(&id.to_ascii_lowercase()) {
        return Err(ApiError::forbidden(format!(
            "Memory access is not enabled for environment “{id}”. The owner enables it in Settings → Memory; the vault never leaves the control PC."
        )));
    }
    Ok(Some(id.to_string()))
}

fn require_vault(config: &MemoryConfig) -> Result<PathBuf, ApiError> {
    if config.vault_path.is_empty() {
        return Err(ApiError::invalid_request(
            "No memory vault is configured. Set the vault folder in Settings → Memory first.",
        ));
    }
    let vault = PathBuf::from(&config.vault_path);
    let canonical = vault
        .canonicalize()
        .map_err(|_| ApiError::invalid_request(format!("Vault folder {} was not found on this PC.", config.vault_path)))?;
    if !canonical.join(".obsidian").is_dir() {
        return Err(ApiError::invalid_request(format!(
            "{} is not an Obsidian vault (no .obsidian folder).",
            config.vault_path
        )));
    }
    Ok(canonical)
}

// ---------------------------------------------------------------------------
// Retrieval ranking
// ---------------------------------------------------------------------------

fn tokenize(text: &str) -> Vec<String> {
    const STOP: &[&str] = &[
        "the", "a", "an", "and", "or", "of", "to", "in", "is", "it", "for", "on", "with", "as",
        "at", "by", "be", "this", "that", "from", "le", "la", "les", "de", "des", "du", "et",
        "en", "un", "une", "est", "dans", "pour", "sur",
    ];
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() >= 2 && !STOP.contains(t))
        .map(str::to_string)
        .collect()
}

struct Note {
    rel_path: String,
    title: String,
    body: String,
    headings: String,
    tags: String,
    status: Option<String>,
    modified_ms: i64,
}

fn parse_note(rel_path: String, text: &str, modified_ms: i64) -> Note {
    let mut title = Path::new(&rel_path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut headings = String::new();
    let mut tags = String::new();
    let mut status = None;
    let mut in_frontmatter = false;
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if index == 0 && trimmed == "---" {
            in_frontmatter = true;
            continue;
        }
        if in_frontmatter {
            if trimmed == "---" {
                in_frontmatter = false;
            } else if let Some((key, value)) = trimmed.split_once(':') {
                match key.trim().to_ascii_lowercase().as_str() {
                    "title" => title = value.trim().trim_matches('"').to_string(),
                    "status" => status = Some(value.trim().trim_matches('"').to_ascii_lowercase()),
                    "tags" | "tag" => tags.push_str(value),
                    _ => {}
                }
            }
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix('#') {
            let heading = heading.trim_start_matches('#').trim();
            if trimmed.starts_with("# ") && title == Path::new(&rel_path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() {
                title = heading.to_string();
            }
            headings.push_str(heading);
            headings.push(' ');
        }
        for word in trimmed.split_whitespace() {
            if let Some(tag) = word.strip_prefix('#').filter(|t| !t.is_empty()) {
                tags.push_str(tag);
                tags.push(' ');
            }
        }
    }
    Note { rel_path, title, body: text.to_string(), headings, tags, status, modified_ms }
}

/// Walk the vault jailed: no symlinked dirs/files, no Obsidian/git
/// internals, capped count and per-note size.
fn scan_vault(vault: &Path) -> (Vec<Note>, bool) {
    let mut notes = Vec::new();
    let mut truncated = false;
    let mut stack = vec![vault.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else { continue };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !matches!(name, ".obsidian" | ".git" | ".trash") {
                    stack.push(path);
                }
            } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("md")) {
                if notes.len() >= MAX_NOTES_SCANNED {
                    truncated = true;
                    continue;
                }
                if meta.len() > MAX_NOTE_BYTES {
                    truncated = true;
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else { continue };
                let rel = path
                    .strip_prefix(vault)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let modified_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                notes.push(parse_note(rel, &text, modified_ms));
            }
        }
    }
    (notes, truncated)
}

fn excerpt(body: &str, terms: &[String]) -> String {
    let lower = body.to_lowercase();
    let mut best: Option<usize> = None;
    for term in terms {
        if let Some(at) = lower.find(term.as_str()) {
            best = Some(best.map_or(at, |b| b.min(at)));
        }
    }
    let chars: Vec<char> = body.chars().collect();
    let start = match best {
        Some(byte_at) => {
            let char_at = body[..byte_at].chars().count();
            char_at.saturating_sub(80)
        }
        None => 0,
    };
    let slice: String = chars.iter().skip(start).take(EXCERPT_CHARS).collect();
    let cleaned = slice.split_whitespace().collect::<Vec<_>>().join(" ");
    if start > 0 { format!("…{cleaned}") } else { cleaned }
}

/// BM25 with field boosts + phrase boost + recency decay. Pure over the
/// scanned notes so the relevance fixture can benchmark it directly.
fn rank(
    notes: &[Note],
    query: &str,
    limit: usize,
    include_superseded: bool,
    half_life_days: u32,
    now: i64,
) -> Vec<MemoryHit> {
    let terms = tokenize(query);
    if terms.is_empty() || notes.is_empty() {
        return Vec::new();
    }
    let unique_terms: Vec<&String> = {
        let mut seen = HashSet::new();
        terms.iter().filter(|t| seen.insert(t.as_str())).collect()
    };
    // Weighted term frequencies per note: title ×3, headings/tags ×2,
    // path ×1.5 (as integer-ish weights), body ×1.
    struct Scored<'a> {
        note: &'a Note,
        tf: HashMap<String, f64>,
        len: f64,
    }
    let mut docs: Vec<Scored> = Vec::new();
    let mut df: HashMap<&str, usize> = HashMap::new();
    for note in notes {
        if !include_superseded
            && matches!(note.status.as_deref(), Some("superseded" | "rejected" | "archived"))
        {
            continue;
        }
        let mut tf: HashMap<String, f64> = HashMap::new();
        let mut len = 0f64;
        for (text, weight) in [
            (note.title.as_str(), 3.0),
            (note.headings.as_str(), 2.0),
            (note.tags.as_str(), 2.0),
            (note.rel_path.as_str(), 1.5),
            (note.body.as_str(), 1.0),
        ] {
            for token in tokenize(text) {
                *tf.entry(token).or_default() += weight;
                len += weight;
            }
        }
        for term in &unique_terms {
            if tf.contains_key(term.as_str()) {
                *df.entry(term.as_str()).or_default() += 1;
            }
        }
        docs.push(Scored { note, tf, len });
    }
    if docs.is_empty() {
        return Vec::new();
    }
    let avg_len = docs.iter().map(|d| d.len).sum::<f64>() / docs.len() as f64;
    let total = docs.len() as f64;
    let phrase = query.trim().to_lowercase();
    let mut hits: Vec<MemoryHit> = Vec::new();
    for doc in &docs {
        let mut score = 0f64;
        let mut reasons: Vec<String> = Vec::new();
        for term in &unique_terms {
            let Some(&tf) = doc.tf.get(term.as_str()) else { continue };
            let doc_freq = *df.get(term.as_str()).unwrap_or(&0) as f64;
            let idf = (1.0 + (total - doc_freq + 0.5) / (doc_freq + 0.5)).ln();
            let norm = 1.0 - 0.75 + 0.75 * (doc.len / avg_len.max(1.0));
            score += idf * (tf * 2.2) / (tf + 1.2 * norm);
        }
        if score <= 0.0 {
            continue;
        }
        let title_lower = doc.note.title.to_lowercase();
        if unique_terms.iter().any(|t| title_lower.contains(t.as_str())) {
            reasons.push("title match".into());
        }
        if phrase.chars().count() >= 4 && doc.note.body.to_lowercase().contains(&phrase) {
            score *= 1.5;
            reasons.push("exact phrase".into());
        }
        if doc.note.status.as_deref() == Some("active") {
            score *= 1.1;
            reasons.push("status: active".into());
        }
        // Recency decay, floored so an old canonical note is demoted,
        // never buried under any recent mention.
        let age_days = ((now - doc.note.modified_ms).max(0) as f64) / DAY_MS as f64;
        let decay = 0.5f64.powf(age_days / half_life_days.max(1) as f64);
        score *= 0.35 + 0.65 * decay;
        if age_days < 30.0 {
            reasons.push("recently updated".into());
        } else if decay < 0.5 {
            reasons.push("older note (decayed)".into());
        }
        hits.push(MemoryHit {
            path: doc.note.rel_path.clone(),
            title: doc.note.title.clone(),
            excerpt: excerpt(&doc.note.body, &terms),
            score: (score * 1000.0).round() / 1000.0,
            modified_ms: doc.note.modified_ms,
            decay: (decay * 1000.0).round() / 1000.0,
            reasons,
        });
    }
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then(a.path.cmp(&b.path)));
    hits.truncate(limit);
    hits
}

pub fn search(
    dirs: &MemoryDirs,
    request: MemorySearchRequest,
    now: i64,
) -> Result<MemorySearchResult, ApiError> {
    let config = load_config(dirs)?;
    if !config.retrieval_enabled {
        return Err(ApiError::forbidden(
            "Memory retrieval is off. The owner enables it in Settings → Memory (opt-in).",
        ));
    }
    authorize_environment(dirs, &config, request.environment_id.as_deref())?;
    if request.query.trim().is_empty() {
        return Err(ApiError::invalid_request("Search query is empty."));
    }
    let vault = require_vault(&config)?;
    let (notes, truncated) = scan_vault(&vault);
    let scanned = notes.len() as u64;
    let limit = request.limit.unwrap_or(8).clamp(1, MAX_HITS) as usize;
    let hits = rank(&notes, &request.query, limit, request.include_superseded, config.decay_half_life_days, now);
    Ok(MemorySearchResult { hits, scanned, truncated })
}

// ---------------------------------------------------------------------------
// Reviewed write-back queue
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct QueueFile {
    #[serde(default)]
    proposals: Vec<MemoryProposal>,
}

fn load_queue(dirs: &MemoryDirs) -> Result<QueueFile, ApiError> {
    let path = dirs.state.join(QUEUE_FILE);
    if !path.exists() {
        return Ok(QueueFile::default());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| failed(format!("Could not read {}: {e}", path.display())))?;
    serde_json::from_str(&text)
        .map_err(|e| failed(format!("{} is not valid JSON ({e}); the queue was not changed", path.display())))
}

fn save_queue(dirs: &MemoryDirs, queue: &QueueFile) -> Result<(), ApiError> {
    let text = serde_json::to_string_pretty(queue)
        .map_err(|e| failed(format!("Could not encode memory queue: {e}")))?;
    write_atomic(&dirs.state, QUEUE_FILE, &format!("{text}\n"))
}

/// Expire stale pending proposals in place; returns whether anything moved.
fn expire_stale(queue: &mut QueueFile, now: i64) -> bool {
    let mut changed = false;
    for proposal in &mut queue.proposals {
        if proposal.status == "pending" && now > proposal.expires_ms {
            proposal.status = "expired".into();
            proposal.decided_ms = Some(now);
            proposal.decision_note = Some("Expired without owner review.".into());
            changed = true;
        }
    }
    changed
}

fn slug(title: &str) -> String {
    let slug: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let slug: String = slug.chars().take(60).collect();
    if slug.is_empty() { "lesson".into() } else { slug }
}

/// A vault-relative `.md` target, jailed: no absolute paths, no `..`, no
/// internals. The final canonical check happens again at write time.
fn validate_target(raw: Option<&str>, title: &str) -> Result<String, ApiError> {
    let target = match raw.map(str::trim).filter(|t| !t.is_empty()) {
        Some(target) => target.replace('\\', "/"),
        None => format!("Inbox/Agent lessons/{}.md", slug(title)),
    };
    let path = Path::new(&target);
    if path.is_absolute()
        || path.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        || !target.to_lowercase().ends_with(".md")
        || target.split('/').any(|part| matches!(part, ".obsidian" | ".git" | ".trash" | ""))
    {
        return Err(ApiError::invalid_request(format!(
            "Target “{target}” must be a vault-relative .md path inside the vault."
        )));
    }
    Ok(target)
}

/// Obvious secret material never enters the queue (and therefore never the
/// vault). Deliberately narrow: labelled assignments and known key shapes.
fn contains_secret(text: &str) -> bool {
    let lower = text.to_lowercase();
    let labelled = ["api_key", "api-key", "apikey", "password", "secret", "token", "private key"]
        .iter()
        .any(|label| {
            lower.match_indices(label).any(|(at, _)| {
                let rest = &lower[at + label.len()..];
                let rest = rest.trim_start_matches([' ', '\t']);
                (rest.starts_with('=') || rest.starts_with(':'))
                    && rest[1..].trim().chars().count() >= 8
            })
        });
    labelled
        || text.contains("-----BEGIN")
        || ["sk-", "ghp_", "github_pat_", "xoxb-", "AKIA"].iter().any(|prefix| {
            text.match_indices(prefix).any(|(at, _)| {
                text[at + prefix.len()..].chars().take_while(|c| c.is_alphanumeric() || *c == '-' || *c == '_').count() >= 16
            })
        })
}

fn validate_proposal_text(title: &str, body: &str, evidence: &[String]) -> Result<(), ApiError> {
    if title.trim().is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return Err(ApiError::invalid_request(format!("Proposal title must be 1–{MAX_TITLE_CHARS} characters.")));
    }
    if body.trim().is_empty() || body.chars().count() > MAX_BODY_CHARS {
        return Err(ApiError::invalid_request(format!("Proposal body must be 1–{MAX_BODY_CHARS} characters.")));
    }
    if evidence.len() > 10 || evidence.iter().any(|e| e.chars().count() > 500) {
        return Err(ApiError::invalid_request("Evidence is capped at 10 entries of 500 characters."));
    }
    if contains_secret(title) || contains_secret(body) || evidence.iter().any(|e| contains_secret(e)) {
        return Err(ApiError::invalid_request(
            "Proposal looks like it contains secret material; secrets never enter the memory queue or vault.",
        ));
    }
    Ok(())
}

fn title_similarity(a: &str, b: &str) -> f64 {
    let a: HashSet<String> = tokenize(a).into_iter().collect();
    let b: HashSet<String> = tokenize(b).into_iter().collect();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let shared = a.intersection(&b).count() as f64;
    shared / a.union(&b).count() as f64
}

/// Recompute overlap flags among pending proposals (same target, or
/// near-duplicate titles). Flags are advisory until approval, where they
/// require an explicit owner `force`.
fn refresh_conflicts(queue: &mut QueueFile) {
    let pending: Vec<(String, String, String)> = queue
        .proposals
        .iter()
        .filter(|p| p.status == "pending")
        .map(|p| (p.id.clone(), p.target_path.clone(), p.title.clone()))
        .collect();
    for proposal in &mut queue.proposals {
        if proposal.status != "pending" {
            proposal.conflict_with.clear();
            continue;
        }
        proposal.conflict_with = pending
            .iter()
            .filter(|(id, target, title)| {
                id != &proposal.id
                    && (target.eq_ignore_ascii_case(&proposal.target_path)
                        || title_similarity(title, &proposal.title) >= 0.6)
            })
            .map(|(id, _, _)| id.clone())
            .collect();
    }
}

fn proposal_id(now: i64, title: &str, body: &str, session: Option<&str>) -> String {
    format!("mem-{now}-{}", &content_hash(&format!("{title}\n{body}\n{}", session.unwrap_or("")))[..8])
}

fn insert_proposal(
    queue: &mut QueueFile,
    config: &MemoryConfig,
    input: MemoryProposalInput,
    environment_id: Option<String>,
    now: i64,
) -> Result<MemoryProposal, ApiError> {
    validate_proposal_text(&input.title, &input.body, &input.evidence)?;
    let kind = match input.kind.trim().to_ascii_lowercase().as_str() {
        "" | "note" => "note",
        "lesson" => "lesson",
        other => return Err(ApiError::invalid_request(format!("Unknown proposal kind “{other}” (lesson|note)."))),
    };
    let target_path = validate_target(input.target_path.as_deref(), &input.title)?;
    // Idempotent re-proposal: same title+body already pending/approved
    // returns the existing row instead of queueing a duplicate.
    if let Some(existing) = queue.proposals.iter().find(|p| {
        matches!(p.status.as_str(), "pending" | "approved")
            && p.title == input.title.trim()
            && p.body == input.body.trim()
    }) {
        return Ok(existing.clone());
    }
    let proposal = MemoryProposal {
        id: proposal_id(now, &input.title, &input.body, input.session_id.as_deref()),
        kind: kind.into(),
        title: input.title.trim().to_string(),
        body: input.body.trim().to_string(),
        target_path,
        environment_id,
        session_id: input.session_id,
        evidence: input.evidence,
        status: "pending".into(),
        created_ms: now,
        expires_ms: now + config.proposal_ttl_days as i64 * DAY_MS,
        conflict_with: Vec::new(),
        base_hash: input.base_hash,
        decided_ms: None,
        decision_note: None,
        saved_path: None,
    };
    queue.proposals.push(proposal.clone());
    refresh_conflicts(queue);
    Ok(queue.proposals.iter().find(|p| p.id == proposal.id).cloned().unwrap_or(proposal))
}

pub fn create_proposal(
    dirs: &MemoryDirs,
    input: MemoryProposalInput,
    now: i64,
) -> Result<MemoryProposal, ApiError> {
    let config = load_config(dirs)?;
    if !config.writeback_enabled {
        return Err(ApiError::forbidden(
            "Reviewed write-back is off. The owner enables it in Settings → Memory (opt-in); agents cannot write to the vault directly.",
        ));
    }
    if input.kind.trim().eq_ignore_ascii_case("lesson") && !config.lesson_capture_enabled {
        return Err(ApiError::forbidden("Lesson capture is off in Settings → Memory (opt-in)."));
    }
    let environment_id = authorize_environment(dirs, &config, input.environment_id.as_deref())?;
    require_vault(&config)?;
    let mut queue = load_queue(dirs)?;
    expire_stale(&mut queue, now);
    let proposal = insert_proposal(&mut queue, &config, input, environment_id, now)?;
    save_queue(dirs, &queue)?;
    Ok(proposal)
}

pub fn list_queue(dirs: &MemoryDirs, now: i64) -> Result<MemoryQueue, ApiError> {
    let mut queue = load_queue(dirs)?;
    if expire_stale(&mut queue, now) {
        refresh_conflicts(&mut queue);
        save_queue(dirs, &queue)?;
    }
    let mut proposals: Vec<MemoryProposal> =
        queue.proposals.iter().filter(|p| p.status == "pending").cloned().collect();
    proposals.sort_by_key(|p| p.created_ms);
    let mut recently_saved: Vec<MemoryProposal> =
        queue.proposals.iter().filter(|p| p.status == "approved").cloned().collect();
    recently_saved.sort_by_key(|p| std::cmp::Reverse(p.decided_ms.unwrap_or(p.created_ms)));
    recently_saved.truncate(20);
    Ok(MemoryQueue { proposals, recently_saved })
}

/// Write an approved proposal into the vault: create with frontmatter, or
/// append a provenance-stamped section. Existing-note writes require the
/// base hash to still match when the proposer supplied one.
fn write_approved(vault: &Path, proposal: &MemoryProposal, now: i64) -> Result<String, ApiError> {
    let target = validate_target(Some(&proposal.target_path), &proposal.title)?;
    let path = vault.join(&target);
    // Jail: every existing ancestor must canonicalize inside the vault
    // (a symlinked folder inside the vault must not smuggle the write out).
    let mut ancestor = path.parent().map(Path::to_path_buf);
    while let Some(dir) = ancestor {
        if dir.exists() {
            let canonical = dir.canonicalize().map_err(|e| failed(format!("Could not resolve {}: {e}", dir.display())))?;
            if !canonical.starts_with(vault) {
                return Err(ApiError::forbidden("Target resolves outside the vault; write refused."));
            }
            break;
        }
        ancestor = dir.parent().map(Path::to_path_buf);
    }
    if path.exists() && std::fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return Err(ApiError::forbidden("Target note is a symlink; write refused."));
    }
    let provenance = format!(
        "Proposed by agent{} · session {} · approved by owner · proposal {}",
        proposal.environment_id.as_deref().map(|e| format!(" (environment {e})")).unwrap_or_default(),
        proposal.session_id.as_deref().unwrap_or("unknown"),
        proposal.id,
    );
    let evidence = if proposal.evidence.is_empty() {
        String::new()
    } else {
        format!("\n\nEvidence:\n{}", proposal.evidence.iter().map(|e| format!("- {e}")).collect::<Vec<_>>().join("\n"))
    };
    let section = format!("\n\n## {}\n\n{}\n\n_{provenance} _{evidence}\n", proposal.title, proposal.body);
    let content = if path.exists() {
        let existing = std::fs::read_to_string(&path)
            .map_err(|e| failed(format!("Could not read {}: {e}", path.display())))?;
        if let Some(base) = &proposal.base_hash {
            if &content_hash(&existing) != base {
                return Err(conflict(format!(
                    "“{target}” changed since this proposal was made; it was not merged. Re-propose against the current note."
                )));
            }
        }
        format!("{}{section}", existing.trim_end())
    } else {
        format!(
            "---\ntitle: \"{}\"\nstatus: active\nsource: rally-memory-loop\ncreated_ms: {now}\n---\n\n# {}\n\n{}\n\n_{provenance} _{evidence}\n",
            proposal.title.replace('"', "'"),
            proposal.title,
            proposal.body,
        )
    };
    let parent = path.parent().ok_or_else(|| failed("Target has no parent folder"))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| failed(format!("Could not create {}: {e}", parent.display())))?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("note.md").to_string();
    write_atomic(parent, &file_name, &content)?;
    Ok(target)
}

pub fn decide_proposal(
    dirs: &MemoryDirs,
    id: &str,
    request: MemoryDecisionRequest,
    now: i64,
) -> Result<MemoryProposal, ApiError> {
    let config = load_config(dirs)?;
    let mut queue = load_queue(dirs)?;
    expire_stale(&mut queue, now);
    refresh_conflicts(&mut queue);
    let index = queue
        .proposals
        .iter()
        .position(|p| p.id == id)
        .ok_or_else(|| ApiError::Typed {
            status: StatusCode::NOT_FOUND,
            body: serde_json::json!({ "_tag": "MemoryProposalNotFound", "message": format!("No memory proposal “{id}”.") }),
        })?;
    if queue.proposals[index].status != "pending" {
        let status = queue.proposals[index].status.clone();
        save_queue(dirs, &queue)?;
        return Err(conflict(format!("Proposal is already {status}; only pending proposals can be decided.")));
    }
    match request.decision.trim().to_ascii_lowercase().as_str() {
        "reject" => {
            let proposal = &mut queue.proposals[index];
            proposal.status = "rejected".into();
            proposal.decided_ms = Some(now);
            proposal.decision_note = request.note;
        }
        "approve" => {
            if !queue.proposals[index].conflict_with.is_empty() && !request.force {
                save_queue(dirs, &queue)?;
                return Err(conflict(
                    "This proposal overlaps another pending proposal (same target or near-duplicate title). Reject the other one, or approve with force after comparing them.",
                ));
            }
            // The owner's approve is the consent; it drains the queue even
            // if write-back was toggled off after the proposal arrived.
            let vault = require_vault(&config)?;
            let proposal = queue.proposals[index].clone();
            match write_approved(&vault, &proposal, now) {
                Ok(saved_path) => {
                    let row = &mut queue.proposals[index];
                    row.status = "approved".into();
                    row.decided_ms = Some(now);
                    row.decision_note = request.note;
                    row.saved_path = Some(saved_path);
                }
                Err(error) if error.status() == StatusCode::CONFLICT => {
                    let row = &mut queue.proposals[index];
                    row.status = "conflict".into();
                    row.decided_ms = Some(now);
                    row.decision_note = Some("Target note changed since proposal; not merged.".into());
                    refresh_conflicts(&mut queue);
                    save_queue(dirs, &queue)?;
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        }
        other => {
            return Err(ApiError::invalid_request(format!("Decision must be approve or reject, not “{other}”.")));
        }
    }
    refresh_conflicts(&mut queue);
    let decided = queue.proposals[index].clone();
    save_queue(dirs, &queue)?;
    Ok(decided)
}

// ---------------------------------------------------------------------------
// Session-end lesson capture
// ---------------------------------------------------------------------------

/// Capture lessons from a finished session into the review queue. This is
/// the hook the runner/session teardown calls (directly or via
/// `POST /api/rally/memory/session-end`): with opt-ins off — the default —
/// it records nothing and says why, so wiring it unconditionally is safe.
pub fn session_end(
    dirs: &MemoryDirs,
    request: MemorySessionEndRequest,
    now: i64,
) -> Result<MemorySessionEndResult, ApiError> {
    let config = load_config(dirs)?;
    if !config.lesson_capture_enabled || !config.writeback_enabled {
        return Ok(MemorySessionEndResult {
            enabled: false,
            created: Vec::new(),
            skipped: vec!["Lesson capture / reviewed write-back is off (opt-in in Settings → Memory); nothing was captured.".into()],
        });
    }
    let environment_id = match authorize_environment(dirs, &config, request.environment_id.as_deref()) {
        Ok(id) => id,
        Err(_) => {
            return Ok(MemorySessionEndResult {
                enabled: false,
                created: Vec::new(),
                skipped: vec!["This environment has no memory access grant; nothing was captured.".into()],
            });
        }
    };
    if let Err(error) = require_vault(&config) {
        return Ok(MemorySessionEndResult {
            enabled: false,
            created: Vec::new(),
            skipped: vec![format!("No usable vault configured; nothing was captured. ({error:?})")],
        });
    }
    let mut queue = load_queue(dirs)?;
    expire_stale(&mut queue, now);
    let mut created = Vec::new();
    let mut skipped = Vec::new();
    for lesson in request.lessons.iter().take(MAX_LESSONS_PER_SESSION) {
        let input = MemoryProposalInput {
            environment_id: environment_id.clone(),
            session_id: request.session_id.clone(),
            kind: "lesson".into(),
            title: lesson.title.clone(),
            body: lesson.body.clone(),
            target_path: lesson.target_path.clone(),
            evidence: lesson.evidence.clone(),
            base_hash: None,
        };
        match insert_proposal(&mut queue, &config, input, environment_id.clone(), now) {
            Ok(proposal) => {
                if created.iter().any(|p: &MemoryProposal| p.id == proposal.id)
                    || queue.proposals.iter().filter(|p| p.id == proposal.id).count() > 1
                {
                    skipped.push(format!("Duplicate lesson skipped: {}", lesson.title));
                } else if proposal.created_ms != now {
                    skipped.push(format!("Already queued/saved, skipped: {}", lesson.title));
                } else {
                    created.push(proposal);
                }
            }
            Err(error) => skipped.push(format!("Lesson “{}” skipped: {:?}", lesson.title, error.status())),
        }
    }
    if request.lessons.len() > MAX_LESSONS_PER_SESSION {
        skipped.push(format!(
            "Only the first {MAX_LESSONS_PER_SESSION} lessons per session are captured; {} dropped.",
            request.lessons.len() - MAX_LESSONS_PER_SESSION
        ));
    }
    refresh_conflicts(&mut queue);
    // Return the stored rows (conflict flags refreshed).
    let created_ids: HashSet<String> = created.iter().map(|p| p.id.clone()).collect();
    let created: Vec<MemoryProposal> = queue
        .proposals
        .iter()
        .filter(|p| created_ids.contains(&p.id))
        .cloned()
        .collect();
    save_queue(dirs, &queue)?;
    Ok(MemorySessionEndResult { enabled: true, created, skipped })
}

/// Config as the GUI should render it, with environment grants pruned to
/// saved environments (a deleted environment loses access immediately).
pub fn effective_config(dirs: &MemoryDirs) -> Result<MemoryConfig, ApiError> {
    let mut config = load_config(dirs)?;
    let saved = saved_environment_names(&dirs.config);
    config
        .environment_access
        .retain(|name, _| saved.contains(&name.to_ascii_lowercase()));
    Ok(config)
}

pub fn update_config(dirs: &MemoryDirs, config: MemoryConfig) -> Result<MemoryConfig, ApiError> {
    // Grants for unknown environments are dropped at save, not stored as
    // latent access for a future environment that reuses the name.
    let saved = saved_environment_names(&dirs.config);
    let mut config = config;
    config
        .environment_access
        .retain(|name, enabled| *enabled && saved.contains(&name.to_ascii_lowercase()));
    let saved_config = save_config(dirs, config)?;
    Ok(saved_config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rally_server::MemoryLessonInput;

    const NOW: i64 = 1_800_000_000_000;

    fn fixture() -> (tempfile::TempDir, MemoryDirs, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let dirs = MemoryDirs { config: dir.path().join("config"), state: dir.path().join("state") };
        let vault = dir.path().join("vault");
        std::fs::create_dir_all(vault.join(".obsidian")).unwrap();
        (dir, dirs, vault)
    }

    fn note(vault: &Path, rel: &str, body: &str, age_days: i64) {
        let path = vault.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, body).unwrap();
        let when = filetime_now_minus(age_days);
        set_mtime(&path, when);
    }

    fn filetime_now_minus(age_days: i64) -> i64 {
        NOW - age_days * DAY_MS
    }

    fn set_mtime(path: &Path, ms: i64) {
        // No filetime dependency: shell out to `touch -d @<secs>` (tests run
        // on the same Unix hosts rally targets); ignore failure — ranking
        // tests that need age assert through `rank` directly instead.
        let _ = std::process::Command::new("touch")
            .args(["-d", &format!("@{}", ms / 1000), path.to_str().unwrap()])
            .status();
    }

    fn enable_all(dirs: &MemoryDirs, vault: &Path) {
        update_config(
            dirs,
            MemoryConfig {
                vault_path: vault.to_string_lossy().into_owned(),
                retrieval_enabled: true,
                writeback_enabled: true,
                lesson_capture_enabled: true,
                ..Default::default()
            },
        )
        .unwrap();
    }

    #[test]
    fn everything_defaults_off_and_search_is_refused() {
        let (_dir, dirs, vault) = fixture();
        note(&vault, "a.md", "# Alpha\nhello memory", 0);
        let config = load_config(&dirs).unwrap();
        assert!(!config.retrieval_enabled && !config.writeback_enabled && !config.lesson_capture_enabled);
        assert!(config.environment_access.is_empty());
        let error = search(&dirs, MemorySearchRequest { query: "memory".into(), ..Default::default() }, NOW).unwrap_err();
        assert_eq!(error.status(), StatusCode::FORBIDDEN);
        // Session-end with opt-ins off is a safe no-op, not an error.
        let result = session_end(&dirs, MemorySessionEndRequest {
            lessons: vec![MemoryLessonInput { title: "L".into(), body: "B".into(), ..Default::default() }],
            ..Default::default()
        }, NOW).unwrap();
        assert!(!result.enabled && result.created.is_empty());
        assert!(list_queue(&dirs, NOW).unwrap().proposals.is_empty());
    }

    #[test]
    fn per_environment_access_is_enforced_server_side() {
        let (_dir, dirs, vault) = fixture();
        note(&vault, "a.md", "# Alpha\nmemory retrieval ranking", 0);
        std::fs::create_dir_all(&dirs.config).unwrap();
        std::fs::write(dirs.config.join(MACHINES_FILE), r#"{"machines":[{"name":"scraper","ssh":"scraper"}]}"#).unwrap();
        enable_all(&dirs, &vault);
        let query = |env: &str| MemorySearchRequest {
            query: "retrieval ranking".into(),
            environment_id: Some(env.into()),
            ..Default::default()
        };
        // Saved but not granted → 403. Granted-but-unknown → dropped at save.
        assert_eq!(search(&dirs, query("scraper"), NOW).unwrap_err().status(), StatusCode::FORBIDDEN);
        let mut config = load_config(&dirs).unwrap();
        config.environment_access.insert("ghost".into(), true);
        let saved = update_config(&dirs, config).unwrap();
        assert!(!saved.environment_access.contains_key("ghost"), "unknown env grant must not persist");
        assert_eq!(search(&dirs, query("ghost"), NOW).unwrap_err().status(), StatusCode::FORBIDDEN);
        // Explicit grant → allowed; local always allowed.
        let mut config = load_config(&dirs).unwrap();
        config.environment_access.insert("scraper".into(), true);
        update_config(&dirs, config).unwrap();
        assert_eq!(search(&dirs, query("scraper"), NOW).unwrap().hits.len(), 1);
        assert_eq!(search(&dirs, query("local"), NOW).unwrap().hits.len(), 1);
    }

    #[test]
    fn queue_lifecycle_conflict_expiry_and_jail() {
        let (_dir, dirs, vault) = fixture();
        enable_all(&dirs, &vault);
        let input = |title: &str, target: &str| MemoryProposalInput {
            kind: "note".into(),
            title: title.into(),
            body: "A durable lesson body.".into(),
            target_path: Some(target.into()),
            ..Default::default()
        };
        // Traversal / internals are refused before queueing.
        assert_eq!(create_proposal(&dirs, input("Escape", "../outside.md"), NOW).unwrap_err().status(), StatusCode::BAD_REQUEST);
        assert_eq!(create_proposal(&dirs, input("Internal", ".obsidian/x.md"), NOW).unwrap_err().status(), StatusCode::BAD_REQUEST);
        // Secrets never enter the queue.
        let mut secret = input("Keys", "Inbox/keys.md");
        secret.body = "api_key = abcdefghijklmnop".into();
        assert_eq!(create_proposal(&dirs, secret, NOW).unwrap_err().status(), StatusCode::BAD_REQUEST);

        let first = create_proposal(&dirs, input("Retry policy", "Projects/retry.md"), NOW).unwrap();
        let second = create_proposal(&dirs, input("Retry policy v2", "Projects/retry.md"), NOW).unwrap();
        // Overlapping proposals flag each other; approve needs force.
        let queue = list_queue(&dirs, NOW).unwrap();
        assert!(queue.proposals.iter().all(|p| !p.conflict_with.is_empty()), "{queue:?}");
        let decide = |id: &str, decision: &str, force: bool| {
            decide_proposal(&dirs, id, MemoryDecisionRequest { decision: decision.into(), note: None, force }, NOW)
        };
        assert_eq!(decide(&first.id, "approve", false).unwrap_err().status(), StatusCode::CONFLICT);
        assert!(!vault.join("Projects/retry.md").exists(), "nothing lands before owner approval");
        decide(&second.id, "reject", false).unwrap();
        let approved = decide(&first.id, "approve", false).unwrap();
        assert_eq!(approved.status, "approved");
        let saved = std::fs::read_to_string(vault.join("Projects/retry.md")).unwrap();
        assert!(saved.contains("Retry policy") && saved.contains("approved by owner"));
        assert_eq!(list_queue(&dirs, NOW).unwrap().recently_saved.len(), 1);
        // Deciding twice is a conflict, not a second write.
        assert_eq!(decide(&first.id, "approve", true).unwrap_err().status(), StatusCode::CONFLICT);

        // Base-hash mismatch: note changed since proposal → conflict, no merge.
        let mut stale = input("Append lesson", "Projects/retry.md");
        stale.base_hash = Some(content_hash("some older content"));
        let stale = create_proposal(&dirs, stale, NOW).unwrap();
        assert_eq!(decide(&stale.id, "approve", true).unwrap_err().status(), StatusCode::CONFLICT);
        assert!(!std::fs::read_to_string(vault.join("Projects/retry.md")).unwrap().contains("Append lesson"));

        // Pending proposals expire instead of lingering forever.
        let expiring = create_proposal(&dirs, input("Old idea", "Inbox/old.md"), NOW).unwrap();
        let later = NOW + 31 * DAY_MS;
        assert!(list_queue(&dirs, later).unwrap().proposals.iter().all(|p| p.id != expiring.id));
    }

    #[test]
    fn session_end_captures_dedupes_and_caps() {
        let (_dir, dirs, vault) = fixture();
        enable_all(&dirs, &vault);
        let lesson = |title: &str| MemoryLessonInput {
            title: title.into(),
            body: format!("Body of {title}"),
            evidence: vec!["cargo test passed".into()],
            ..Default::default()
        };
        let request = MemorySessionEndRequest {
            session_id: Some("ses-1".into()),
            lessons: vec![lesson("Cache the index"), lesson("Cache the index"), lesson("Pin the toolchain")],
            ..Default::default()
        };
        let result = session_end(&dirs, request.clone(), NOW).unwrap();
        assert!(result.enabled);
        assert_eq!(result.created.len(), 2, "{result:?}");
        // Re-running the same session-end (retry) creates nothing new.
        let again = session_end(&dirs, request, NOW + 1000).unwrap();
        assert!(again.created.is_empty(), "{again:?}");
        assert_eq!(list_queue(&dirs, NOW).unwrap().proposals.len(), 2);
    }

    /// Relevance fixture + micro-benchmark: a small synthetic vault with
    /// known-relevant notes per query. Asserts ranking quality (precision@1
    /// and MRR) and reports scan+rank latency; this is a regression gate,
    /// not a claim about any real vault.
    #[test]
    fn retrieval_relevance_fixture_and_micro_benchmark() {
        let (_dir, dirs, vault) = fixture();
        let notes: &[(&str, &str, i64)] = &[
            ("Projects/Rally/memory-loop.md", "# Memory learning loop\n---\nstatus: active\n---\nReviewed write-back queue, lesson capture at session end, retrieval ranking with decay. #memory #rally", 2),
            ("Projects/Rally/environments.md", "# Environments\nControl machine holds config and credentials; environments run workspaces over ssh or url. Memory access per environment through the control proxy.", 5),
            ("Knowledge/rust-async.md", "# Rust async\nTokio tasks, spawn_blocking for filesystem walks, channels for backpressure.", 40),
            ("Knowledge/sqlite.md", "# SQLite notes\nWAL mode, migrations, indexes for session queries.", 90),
            ("Projects/Studio/darija-voice.md", "# Darija voice\nNatural Moroccan Darija narration, voice selection, pronunciation corrections.", 10),
            ("Projects/Studio/thumbnail.md", "# Thumbnails\nContrast, one subject, readable text at small size.", 200),
            ("Knowledge/obsidian.md", "# Obsidian vault\nWikilinks, frontmatter, graph view, daily notes in the Memory Vault vault.", 15),
            ("Archive/old-memory-plan.md", "---\nstatus: superseded\n---\n# Old memory plan\nCopy the whole vault to every environment and write directly without review.", 300),
            ("Knowledge/git-worktrees.md", "# Git worktrees\nOne worktree per task, remove after merge, never force.", 25),
            ("Projects/Rally/gui-settings.md", "# GUI settings\nSettings pages for models, environments, memory and sandbox toggles.", 3),
            ("Knowledge/ffmpeg.md", "# ffmpeg\nScene detection, loudness normalization, caption burn-in.", 120),
            ("Inbox/random.md", "# Random\nShopping list and a note about ranking movies by decay of interest.", 1),
        ];
        for (rel, body, age) in notes {
            // Frontmatter must lead the file for status parsing; the two
            // notes above already place it first where it matters.
            note(&vault, rel, body, *age);
        }
        enable_all(&dirs, &vault);
        let cases: &[(&str, &str)] = &[
            ("reviewed write-back queue lesson capture", "Projects/Rally/memory-loop.md"),
            ("per environment memory access control proxy", "Projects/Rally/environments.md"),
            ("spawn_blocking filesystem tokio", "Knowledge/rust-async.md"),
            ("obsidian wikilinks frontmatter vault", "Knowledge/obsidian.md"),
            ("darija narration voice pronunciation", "Projects/Studio/darija-voice.md"),
            ("git worktree remove after merge", "Knowledge/git-worktrees.md"),
        ];
        let started = std::time::Instant::now();
        let mut reciprocal_rank = 0f64;
        let mut precision_at_1 = 0f64;
        for (query, expected) in cases {
            let result = search(&dirs, MemorySearchRequest { query: query.to_string(), limit: Some(5), ..Default::default() }, NOW).unwrap();
            assert!(!result.hits.is_empty(), "no hits for {query}");
            assert!(
                result.hits.iter().all(|h| h.path != "Archive/old-memory-plan.md"),
                "superseded note must be excluded by default for {query}"
            );
            assert!(result.hits.iter().all(|h| h.excerpt.chars().count() <= EXCERPT_CHARS + 1));
            if result.hits[0].path == *expected {
                precision_at_1 += 1.0;
            }
            let rank = result.hits.iter().position(|h| h.path == *expected).map(|i| i + 1);
            reciprocal_rank += rank.map(|r| 1.0 / r as f64).unwrap_or(0.0);
            println!("query={query:?} top={} expected={expected}", result.hits[0].path);
        }
        let elapsed = started.elapsed();
        let p1 = precision_at_1 / cases.len() as f64;
        let mrr = reciprocal_rank / cases.len() as f64;
        println!(
            "memory retrieval fixture: notes={} queries={} precision@1={p1:.3} MRR={mrr:.3} total={elapsed:?} per-query={:?}",
            notes.len(),
            cases.len(),
            elapsed / cases.len() as u32
        );
        assert!(p1 >= 0.8, "precision@1 {p1}");
        assert!(mrr >= 0.9, "MRR {mrr}");
    }

    #[test]
    fn decay_demotes_old_notes_and_superseded_can_be_included() {
        let notes = vec![
            parse_note("old.md".into(), "# Ranking\nretrieval ranking decay lesson", NOW - 720 * DAY_MS),
            parse_note("new.md".into(), "# Ranking\nretrieval ranking decay lesson", NOW - DAY_MS),
            parse_note("gone.md".into(), "---\nstatus: superseded\n---\n# Ranking\nretrieval ranking decay lesson", NOW),
        ];
        let hits = rank(&notes, "retrieval ranking", 5, false, 180, NOW);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, "new.md");
        assert!(hits[1].decay < 0.1 && hits[1].reasons.iter().any(|r| r.contains("decayed")));
        let with_superseded = rank(&notes, "retrieval ranking", 5, true, 180, NOW);
        assert_eq!(with_superseded.len(), 3);
    }
}
