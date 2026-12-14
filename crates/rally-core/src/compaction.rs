//! Session compaction (`core/session/compaction.ts`), with the token estimate (`core/util/token.ts`).
//!
//! A summary compaction sends the whole conversation plus the summary prompt to the model, so the request
//! reuses the prompt cache of the normal one, and stores the reply as a checkpoint beside the newest `keep`
//! tokens of conversation, referenced by their first message (`metadata.keepID`) and sent as text:
//!
//! ```text
//!   first:  [E1 … E8][E9 E10]                  →  [S1 + "E9 E10"]
//!   again:  [S1 + "E9 E10"][E11 … E18][E19]    →  [S2 + "E19"]      S2 covers the whole current conversation
//! ```
//!
//! Background summaries (`compaction.background`, on by default since 2.3.1): once the context comes within
//! `PRECOMPUTE_LEAD` of the ceiling, the prefix the provider just processed is summarized off the critical path and
//! held until automatic or overflow compaction, when it is swapped in instead of summarizing from scratch
//! ([`Engine::precompute`]).
//!
//! Native (provider-side) compaction is not available: `rally-ai` has no compact endpoint, so a model whose
//! `compaction` policy is `native` fails with `provider.unsupported-operation`, exactly as upstream does when
//! `LLMClient.canCompact` is false.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use futures::StreamExt;
use rally_ai::catalog::ResolvedModel;
use rally_config::schema::CompactionBuffer;
use rally_ai::error::FailureClassification;
use rally_ai::types::{
    ContentPart, GenerationOptions, MediaPart, Message as LlmMessage, Role, SystemPart, ToolContent as LlmToolContent,
    ToolEntry, ToolResultValue,
};
use rally_ai::route::transport::HttpHook;
use rally_ai::{AIError, ErrorKind, LLMEvent, LLMRequest};
use rally_schema::event::SessionEvent;
use rally_schema::message::{AssistantContent, CompactionReason, CompactionStatus, ToolState};
use rally_schema::types::{FinishReason, Metadata, ModelRef, SessionError, TokenUsage, ToolContent};
use rally_schema::Message;
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::bus::Durable1;
use crate::history::is_native_compaction;
use crate::recent_text::{kept, message_to_text};
use crate::runner::{Engine, Loaded};

// ---------------------------------------------------------------------------------------------
// Constants (verbatim)
// ---------------------------------------------------------------------------------------------

/// After each "too long" rejection, the next attempt aims at this share of the first rejected request's size.
pub const SHRINK_STEPS: [f64; 4] = [0.85, 0.7, 0.5, 0.35];
/// The least of the window kept free for the last reply before compaction and for the summary itself.
pub const RESERVE_MIN: i64 = 16_000;
/// Share of the window kept free before automatic compaction. Above `RESERVE_MIN`, the margin between it and
/// `summary_room` absorbs a large step past the trigger, so the whole conversation still goes out unchanged and
/// reuses the cache.
pub const RESERVE_SHARE: f64 = 0.15;
/// A common window size, assumed for the compaction request when the model's window is unknown.
pub const UNKNOWN_WINDOW: i64 = 200_000;
/// A summary gets at least this much output, or the room left if less, even when the estimate margin leaves less.
pub const SUMMARY_OUTPUT_FLOOR: u64 = 32_000;
/// How far one exchange of a summary transcript is shortened, in the order the levels apply: whole; tool outputs
/// cut; tool outputs left out and tool inputs cut; only the user's text, cut; omitted.
pub const OUTPUTS_CLIPPED: usize = 1;
pub const OUTPUTS_REMOVED: usize = 2;
pub const USER_ONLY: usize = 3;
pub const OMITTED: usize = 4;
pub const TRANSCRIPT_LEVELS: [usize; 5] = [0, OUTPUTS_CLIPPED, OUTPUTS_REMOVED, USER_ONLY, OMITTED];
/// Characters kept, from the start and end, of a cut tool input, tool output, or user message.
pub const TRANSCRIPT_CLIP: usize = 2_000;
pub const IMAGE_TOKEN_ESTIMATE: u64 = 1_500;
pub const PDF_TOKEN_ESTIMATE: u64 = 2_000;
/// Default `keep` (tokens of recent conversation kept verbatim beside the summary).
pub const DEFAULT_KEEP: u64 = 15_000;
/// Tokens before the ceiling at which a background summary starts. Writing one takes 30–60 s, and in that time the
/// conversation grows by a few thousand tokens at the median but by 25k or more one time in twenty, when large file
/// reads arrive together. How far ahead to start depends on that growth, not on the window, so the lead is fixed.
pub const PRECOMPUTE_LEAD: f64 = 60_000.0;
/// Prompt caches expire this long after their last use unless the model sets `cache.ttl`.
pub const CACHE_LIFETIME: i64 = 5 * 60_000;
/// A background summary starts only while this much of the latest response's cache lifetime is left.
pub const CACHE_MARGIN: i64 = 30_000;
/// The most text a swapped-in summary keeps verbatim beside it, and the tail at which a held summary is replaced, as
/// a share of the budget. At 40%, a swapped-in context stays under about two thirds of the budget, so the next cycle
/// keeps room; a longer tail makes compaction summarize from scratch instead.
pub const PRECOMPUTED_TAIL_SHARE: f64 = 0.4;
/// Failed background summaries after which no new one starts until the next compaction.
pub const PRECOMPUTE_MAX_FAILURES: u32 = 2;

pub const SUMMARY_TEMPLATE: &str = "You MUST use this format for your response (you may omit sections that aren't applicable). Do not include the <template> tags in your response.
<template>
## Objective
- [one or two brief sentences describing what the user is trying to accomplish]

## Requirements
- [constraints, preferences, requirements, and scope boundaries stated by the user, or \"(none)\"]

## Decisions
- [decisions already made and why, or \"(none)\"]

## Work State
Break the objective into smaller goals and report which are completed, which are being worked on, and which are blocked.
### Completed
- [goals that have been completed; otherwise \"(none)\"]

### Active
- [goals currently being worked on; otherwise \"(none)\"]

### Blocked
- [anything blocking progress, and why; otherwise \"(none)\"]

## Next Move
1. [ordered list of next actions, or \"(none)\"]

## Relevant Files
List the files and directories, other than the current working directory, that another agent would need to open to continue this work. Include at most 15, most important first. Do not list every file that was read or changed. Include paths outside the current working directory when relevant. If none, write \"(none)\".
- `[file or directory path]`: [brief reason it matters]

## Important Context
- [facts the next agent cannot continue without and cannot easily find on its own; or \"(none)\"]
</template>";

pub const SUMMARY_RULES: &str = "Rules:
- Keep each section concise. Use terse, single-line bullets, not prose paragraphs or nested lists.
- Prefer short references over detailed restatement. It is fine to leave out information the next agent can recover from the code or the files listed above.
- Preserve exact file paths, symbols, commands, error strings, URLs, and identifiers.
- Carry forward only user questions or requests that remain unanswered or require further action. Do not repeat ones that newer history has answered or resolved. Preserve exact wording when carrying one forward.
- Preserve consequential workflow state, including whether changes are uncommitted, committed, pushed, under review, or merged.
- Do not mention the summary process or that context was compacted.";

pub const NUDGE: &str = "The previous response did not fill in the required summary template. Do not call tools. Return the summary as text using the exact section headings from the template.";

/// Summaries written with the previous template carry this catch-all heading.
pub const LEGACY_HEADING: &str = "## Additional Context";

/// `buildPrompt(update, legacy)`
pub fn build_prompt(update: bool, legacy: bool) -> String {
    let shared = [
        "Summarize only what the user and the assistant said and did. Leave out instructions and setup the assistant was given rather than told by the user: repository conventions, instruction files such as AGENTS.md, and environment details like the session ID. The next agent receives current versions of all of these separately.",
        SUMMARY_TEMPLATE,
        SUMMARY_RULES,
        "Do not continue the task or call tools.",
        "Return only the structured summary in the requested format. Do not include a preamble, explanation, or other commentary.",
    ];
    let mut parts: Vec<&str> = Vec::new();
    if !update {
        parts.push("You MUST summarize the conversation above into a structured summary that will be given to another agent to resume the work.");
        parts.extend(shared);
        return parts.join("\n\n");
    }
    parts.push("Update the existing checkpoint in the conversation above into one consolidated summary.");
    if legacy {
        parts.push("The existing checkpoint was written with an earlier format that recorded far more detail than this one asks for. Rewrite it at the level of detail described below rather than carrying its detail forward. Keep its requirements, decisions, and open questions; they came from earlier conversation with the user.");
    }
    parts.push("Newer history always takes precedence over the existing checkpoint. Preserve previous information unless newer history clearly contradicts, supersedes, resolves, or makes it stale. If something is no longer relevant to continuing the work, you may remove it.");
    parts.push("Incorporate newer requirements, decisions, progress, and context. Reconcile Work State and Next Move: move completed work out of Active, remove resolved blockers and answered questions, and preserve unresolved or pending work.");
    parts.push("Return only the updated Markdown sections. Do not reproduce the `<conversation-checkpoint>`, `<summary>`, or `<recent-context>` wrapper tags from the previous checkpoint.");
    parts.extend(shared);
    parts.join("\n\n")
}

/// Whether a reply fills the template: some line, trimmed, equals one of the template's heading lines
/// (every template line starting with `##`, which includes the `###` sub-headings).
pub fn filled(text: &str) -> bool {
    let headings: Vec<&str> = SUMMARY_TEMPLATE.split('\n').filter(|l| l.starts_with("##")).collect();
    text.split('\n').any(|line| headings.contains(&line.trim()))
}

// ---------------------------------------------------------------------------------------------
// HO-14: structured checkpoint
// ---------------------------------------------------------------------------------------------

/// The checkpoint schema, in its documented order. Every heading is required: a summary that
/// lacks one is still stored, but flagged `qualityDegraded`.
pub const CHECKPOINT_HEADINGS: [&str; 9] = [
    "Goal",
    "Pending asks",
    "In progress",
    "Next",
    "Done",
    "Decisions",
    "Constraints",
    "Exact identifiers",
    "Unverified",
];

/// The harness-filled heading carrying the user's own words verbatim.
pub const CHECKPOINT_USER_HEADING: &str = "User messages (verbatim)";

/// Code points the harness-filled user section may use.
pub const CHECKPOINT_USER_BUDGET: usize = 8_000;

pub const CHECKPOINT_TEMPLATE: &str = "You MUST use this format for your response (keep every heading, in this order, and write \"(none)\" in a section that does not apply). Do not include the <template> tags in your response.
<template>
## Goal
- [one or two sentences on what the user is trying to accomplish]

## Pending asks
- [every user request not finished, quoted in the user's words with its message number, or \"(none)\"]

## In progress
- [work started but not finished, and where it stands, or \"(none)\"]

## Next
1. [ordered next actions, or \"(none)\"]

## Done
- [work completed and verified, or \"(none)\"]

## Decisions
- [decisions made and why, or \"(none)\"]

## Constraints
- [rules, preferences and scope boundaries from the user or the project, or \"(none)\"]

## Exact identifiers
- [file paths, symbols, commands, error strings and URLs to carry exactly, or \"(none)\"]

## Unverified
- [claims that look done but were not verified, or \"(none)\"]
</template>";

pub const CHECKPOINT_RULES: &str = "Rules:
- Keep each section to terse, single-line bullets, not prose paragraphs or nested lists.
- Prefer short references over detailed restatement; leave out what the next agent can recover from the code or from the files named under Exact identifiers.
- Preserve exact file paths, symbols, commands, error strings, URLs and identifiers; put the ones that must survive exactly under \"Exact identifiers\".
- Carry forward only user asks that remain unanswered or need action; quote them exactly and do not repeat ones newer history resolved.
- Preserve consequential workflow state: uncommitted, committed, pushed, under review or merged.
- The harness appends the user's messages verbatim after your sections; do not repeat them.
- Do not mention the summary process or that context was compacted.";

/// `buildPrompt(update, legacy)` for the structured schema.
pub fn build_checkpoint_prompt(update: bool, legacy: bool) -> String {
    let shared = [
        "Summarize only what the user and the assistant said and did. Leave out instructions and setup the assistant was given rather than told by the user: repository conventions, instruction files such as AGENTS.md, and environment details like the session ID. The next agent receives current versions of all of these separately.",
        CHECKPOINT_TEMPLATE,
        CHECKPOINT_RULES,
        "Do not continue the task or call tools.",
        "Return only the checkpoint in the requested format. Do not include a preamble, explanation, or other commentary.",
    ];
    let mut parts: Vec<&str> = Vec::new();
    if !update {
        parts.push("You MUST summarize the conversation above into a structured checkpoint that will be given to another agent to resume the work.");
        parts.extend(shared);
        return parts.join("\n\n");
    }
    parts.push("Update the existing checkpoint in the conversation above into one consolidated checkpoint.");
    if legacy {
        parts.push("The existing checkpoint was written with an earlier format that recorded far more detail than this one asks for. Rewrite it at the level of detail described below rather than carrying its detail forward. Keep its requirements, decisions, and open questions; they came from earlier conversation with the user.");
    }
    parts.push("Newer history always takes precedence over the existing checkpoint. Preserve previous information unless newer history clearly contradicts, supersedes, resolves, or makes it stale.");
    parts.push("Keep every heading in the fixed order. Move finished work from \"In progress\" to \"Done\", resolve answered asks out of \"Pending asks\", and keep unresolved ones with the user's exact words.");
    parts.push("Return only the updated Markdown sections. Do not reproduce the `<conversation-checkpoint>`, `<summary>`, or `<recent-context>` wrapper tags from the previous checkpoint.");
    parts.extend(shared);
    parts.join("\n\n")
}

/// Whether `text` carries at least one schema heading: the nudge condition for a checkpoint.
pub fn checkpoint_has_heading(text: &str) -> bool {
    text.lines().any(|line| {
        let Some(heading) = line.trim().strip_prefix("## ") else { return false };
        let heading = heading.trim();
        CHECKPOINT_HEADINGS.iter().any(|h| h.eq_ignore_ascii_case(heading)) || heading.eq_ignore_ascii_case(CHECKPOINT_USER_HEADING)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointSection {
    pub heading: String,
    pub body: String,
}

/// A parsed checkpoint: its sections in order and the required headings that were missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub sections: Vec<CheckpointSection>,
    pub missing: Vec<&'static str>,
}

impl Checkpoint {
    pub fn degraded(&self) -> bool {
        !self.missing.is_empty()
    }

    pub fn section(&self, heading: &str) -> Option<&str> {
        self.sections.iter().find(|s| s.heading.eq_ignore_ascii_case(heading)).map(|s| s.body.as_str())
    }
}

/// Parse a checkpoint. Headings are `## ` lines; unknown headings are kept as sections and do not
/// degrade it. Everything after the harness-filled user section is opaque, so a user message that
/// itself contains a heading cannot inject a section.
pub fn parse_checkpoint(text: &str) -> Checkpoint {
    let mut sections: Vec<CheckpointSection> = Vec::new();
    let mut current: Option<CheckpointSection> = None;
    let mut opaque = false;
    for line in text.lines() {
        if !opaque && let Some(heading) = line.strip_prefix("## ") {
            if let Some(mut section) = current.take() {
                // Model sections are trimmed; the harness-filled user section keeps its bytes.
                section.body = section.body.trim_end().to_string();
                sections.push(section);
            }
            let heading = heading.trim().to_string();
            opaque = heading.eq_ignore_ascii_case(CHECKPOINT_USER_HEADING);
            current = Some(CheckpointSection { heading, body: String::new() });
            continue;
        }
        if let Some(section) = current.as_mut() {
            if !section.body.is_empty() {
                section.body.push('\n');
            }
            section.body.push_str(line);
        }
    }
    if let Some(mut section) = current {
        if !opaque {
            section.body = section.body.trim_end().to_string();
        }
        sections.push(section);
    }
    let missing = CHECKPOINT_HEADINGS
        .iter()
        .filter(|heading| !sections.iter().any(|s| s.heading.eq_ignore_ascii_case(heading)))
        .copied()
        .collect();
    Checkpoint { sections, missing }
}

/// The user messages a previous checkpoint already carries verbatim.
fn previous_user_entries(previous: &str) -> Vec<(String, String)> {
    let Some(start) = previous.find(&format!("## {CHECKPOINT_USER_HEADING}")) else { return vec![] };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, String)> = None;
    for line in previous[start..].lines().skip(1) {
        if let Some(id) = line.strip_prefix("### ") {
            if let Some(entry) = current.take() {
                out.push(entry);
            }
            current = Some((id.trim().to_string(), String::new()));
        } else if let Some((_, body)) = current.as_mut() {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(line);
        }
    }
    if let Some(entry) = current {
        out.push(entry);
    }
    out.retain(|(_, text)| !text.is_empty());
    out
}

/// The verbatim user-message section appended to every structured checkpoint: the newest user
/// messages up to `upto`, carried forward from `previous` when this is an update, within `budget`
/// code points. Text is never rewritten; whole messages are kept, newest first, and the oldest are
/// dropped with a marker.
pub fn verbatim_user_block(previous: Option<&str>, messages: &[Message], upto: usize, budget: usize) -> String {
    verbatim_user_block_with_omitted(previous, messages, upto, budget).0
}

/// [`verbatim_user_block`] plus how many older messages its budget dropped: every omission is a
/// degradation the checkpoint records (HO-16).
pub fn verbatim_user_block_with_omitted(
    previous: Option<&str>,
    messages: &[Message],
    upto: usize,
    budget: usize,
) -> (String, usize) {
    let mut entries = previous.map(previous_user_entries).unwrap_or_default();
    for message in messages.iter().take(upto) {
        let Message::User { id, text, .. } = message else { continue };
        if text.trim().is_empty() {
            continue;
        }
        match entries.iter_mut().find(|(entry, _)| entry == id) {
            Some((_, body)) => *body = text.clone(),
            None => entries.push((id.clone(), text.clone())),
        }
    }
    if entries.is_empty() {
        return (String::new(), 0);
    }
    // From the newest back, keep whole messages while they fit; the newest is always kept.
    let mut kept = 0usize;
    let mut used = 0usize;
    for (index, (id, text)) in entries.iter().enumerate().rev() {
        let size = id.chars().count() + text.chars().count() + 5;
        if index + 1 != entries.len() && used + size > budget {
            break;
        }
        used += size;
        kept += 1;
    }
    let omitted = entries.len() - kept;
    let kept = &entries[omitted..];
    let mut out = format!("## {CHECKPOINT_USER_HEADING}");
    if omitted > 0 {
        out.push_str(&format!("\n[{omitted} older user {} omitted to fit the checkpoint budget]", if omitted == 1 { "message" } else { "messages" }));
    }
    for (id, text) in kept {
        out.push_str(&format!("\n### {id}\n{text}"));
    }
    (out, omitted)
}

/// A summary reply as the stored checkpoint: the model's sections plus the harness-filled
/// verbatim user block (unless the model already reproduced it exactly).
pub fn finish_checkpoint(reply: &str, verbatim: &str) -> String {
    let reply = reply.trim_end();
    if verbatim.is_empty() || reply.contains(verbatim) {
        return reply.to_string();
    }
    format!("{reply}\n\n{verbatim}")
}

/// `compaction.checkpoint_schema` (default on): whether the structured checkpoint schema or the
/// legacy free-form template is used. See [`Settings::checkpoint_schema`].

// ---------------------------------------------------------------------------------------------
// HO-15: compaction as an event with a shadowed range, and a crash-detectable lock
// ---------------------------------------------------------------------------------------------

/// Prefix of the compaction lock's kv key: one compaction at a time per session.
pub const LOCK_PREFIX: &str = "compaction-lock";

/// What the lock records: enough to tell a crash from a finished compaction.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompactionLockInfo {
    /// `auto`, `overflow` or `manual`.
    pub trigger: String,
    /// Epoch millis the lock was taken.
    pub started: u64,
    /// The process that took it, so the record says who died.
    pub pid: u32,
}

pub fn lock_key(session: &str) -> String {
    format!("{LOCK_PREFIX}:{session}")
}

/// The lock left for a session, if any.
pub fn lock_info(db: &rally_storage::Database, session: &str) -> Option<CompactionLockInfo> {
    db.kv_get(&lock_key(session)).ok().flatten().and_then(|value| serde_json::from_value(value).ok())
}

/// Whether a session has a running compaction row: the lock's companion.
pub fn running_compaction(db: &rally_storage::Database, session: &str) -> anyhow::Result<bool> {
    use rusqlite::OptionalExtension;
    let running: Option<String> = db.with(|c| {
        c.query_row(
            "SELECT id FROM session_message WHERE session_id = ? AND type = 'compaction' AND json_extract(data, '$.status') = 'running' ORDER BY seq DESC LIMIT 1",
            [session],
            |r| r.get(0),
        )
        .optional()
    })?;
    Ok(running.is_some())
}

/// What a lock means now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockState {
    /// No compaction lock.
    None,
    /// A compaction is running under it.
    Live(CompactionLockInfo),
    /// No compaction is running: the process that held it died (or never started one).
    Orphaned(CompactionLockInfo),
}

pub fn lock_state(db: &rally_storage::Database, session: &str) -> anyhow::Result<LockState> {
    let Some(info) = lock_info(db, session) else { return Ok(LockState::None) };
    Ok(if running_compaction(db, session)? { LockState::Live(info) } else { LockState::Orphaned(info) })
}

/// Remove an orphaned lock, leaving a live one alone. Returns what was removed, so the caller can
/// report the interruption.
pub fn clear_orphaned_lock(db: &rally_storage::Database, session: &str) -> anyhow::Result<Option<CompactionLockInfo>> {
    match lock_state(db, session)? {
        LockState::Orphaned(info) => {
            db.kv_remove(&lock_key(session))?;
            Ok(Some(info))
        }
        _ => Ok(None),
    }
}

/// A held compaction lock, released on drop however the compaction ends.
pub struct CompactionLock<'a> {
    db: &'a rally_storage::Database,
    session: String,
    started: u64,
}

impl<'a> CompactionLock<'a> {
    /// Take the session's lock. An orphaned lock (nothing running) is handed back so the caller can
    /// report the crash, then replaced; a live one refuses rather than racing or wedging.
    pub fn acquire(
        db: &'a rally_storage::Database,
        session: &str,
        trigger: &str,
    ) -> anyhow::Result<(Self, Option<CompactionLockInfo>)> {
        let orphaned = match lock_state(db, session)? {
            LockState::Live(info) => anyhow::bail!(
                "Compaction already running for this session ({} since {})",
                info.trigger,
                info.started
            ),
            LockState::Orphaned(info) => Some(info),
            LockState::None => None,
        };
        let info =
            CompactionLockInfo { trigger: trigger.to_string(), started: rally_schema::id::now_ms(), pid: std::process::id() };
        db.kv_set(&lock_key(session), &serde_json::to_value(&info)?)?;
        Ok((CompactionLock { db, session: session.to_string(), started: info.started }, orphaned))
    }
}

impl Drop for CompactionLock<'_> {
    fn drop(&mut self) {
        // Only our own lock: an orphan takeover could have replaced it.
        if lock_info(self.db, &self.session).is_some_and(|info| info.started == self.started) {
            let _ = self.db.kv_remove(&lock_key(&self.session));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Trigger {
    /// Before a step request; skipped unless due.
    Auto,
    /// The provider just rejected this context as too long.
    Overflow,
    /// `/compact`: `input_id` is the inbox item whose message shows the outcome (the runner already published
    /// `session.compaction.started` for it).
    Manual { input_id: String },
}

impl Trigger {
    fn reason(&self) -> CompactionReason {
        match self {
            Trigger::Manual { .. } => CompactionReason::Manual,
            _ => CompactionReason::Auto,
        }
    }
    fn input_id(&self) -> Option<String> {
        match self {
            Trigger::Manual { input_id } => Some(input_id.clone()),
            _ => None,
        }
    }
}

/// A stable label for the trigger, used in accounting ids and records.
fn trigger_label(trigger: &Trigger) -> &'static str {
    match trigger {
        Trigger::Auto => "auto",
        Trigger::Overflow => "overflow",
        Trigger::Manual { .. } => "manual",
    }
}

/// Component-wise saturating subtraction, for removing already-recorded spend from a total.
fn subtract_tokens(total: &TokenUsage, part: &TokenUsage) -> TokenUsage {
    TokenUsage {
        input: total.input.saturating_sub(part.input),
        output: total.output.saturating_sub(part.output),
        reasoning: total.reasoning.saturating_sub(part.reasoning),
        cache: rally_schema::types::CacheUsage {
            read: total.cache.read.saturating_sub(part.cache.read),
            write: total.cache.write.saturating_sub(part.cache.write),
        },
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CompactOutcome {
    /// Only `auto`/`overflow` skip: the context fits, or automatic compaction is off.
    Skipped,
    Completed,
    Failed(SessionError),
}

/// Returned (as the `anyhow` error) when the cancellation token fires during a compaction. A non-manual
/// compaction has already published `session.compaction.failed{compaction.interrupted}`.
#[derive(Debug, Clone, thiserror::Error)]
#[error("Compaction was interrupted")]
pub struct Interrupted;

/// Compaction settings (`Settings`), folded from config.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub auto: bool,
    /// Room kept free below the model's window before compacting: tokens, or a share such as `"20%"`. Unset keeps
    /// 15%, and at least 16k, free.
    pub buffer: Option<CompactionBuffer>,
    /// Tokens of recent conversation kept verbatim beside the summary.
    pub keep: u64,
    /// Background summaries (`compaction.background`, default true).
    pub background: bool,
    /// HO-18: whether the precompute guards apply (`compaction.precompute`, default guarded).
    pub precompute: PrecomputeMode,
    /// HO-14: the structured checkpoint schema (`compaction.checkpoint_schema`, default on;
    /// `false` is the legacy free-form template).
    pub checkpoint_schema: bool,
    /// HO-16: the post-compaction reload contract (`compaction.reload_contract`, default on).
    pub reload_contract: bool,
    /// HO-13: deterministic tool-result pruning of the summary request
    /// (`compaction.prune_tool_results`, default on).
    pub prune_tool_results: bool,
}

/// HO-18: the precompute policy. `Legacy` starts a background summary wherever the size
/// and cache checks pass; `Guarded` additionally requires the session to be likely to
/// continue and the summary request to fit the summary model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrecomputeMode {
    Legacy,
    #[default]
    Guarded,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            auto: true,
            buffer: None,
            keep: DEFAULT_KEEP,
            background: true,
            precompute: PrecomputeMode::Guarded,
            checkpoint_schema: true,
            reload_contract: true,
            prune_tool_results: true,
        }
    }
}

impl Settings {
    pub fn from_entries(entries: &[rally_config::schema::Entry]) -> Settings {
        let c = rally_config::fold::compaction(entries);
        Settings {
            auto: c.auto.unwrap_or(true),
            buffer: c.buffer,
            keep: c.keep.unwrap_or(DEFAULT_KEEP),
            background: c.background.unwrap_or(true),
            precompute: match c.precompute {
                Some(rally_config::schema::CompactionPrecompute::Legacy) => PrecomputeMode::Legacy,
                _ => PrecomputeMode::Guarded,
            },
            checkpoint_schema: c.checkpoint_schema.unwrap_or(true),
            reload_contract: c.reload_contract.unwrap_or(true),
            prune_tool_results: c.prune_tool_results.unwrap_or(true),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Token estimates (`util/token.ts` + compaction.ts:925-963)
// ---------------------------------------------------------------------------------------------

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `Token.estimate`: `max(0, round(length / 4))` with the UTF-16 length (JS `Math.round`: halves round up).
pub fn token_estimate(s: &str) -> u64 {
    ((js_len(s) + 2) / 4) as u64
}

// --- HO-01: script-aware estimation and calibration -------------------------------------------
//
// `token_estimate` is exact only for ASCII-ish prose: it counts UTF-16 units, so CJK text (one
// unit per character, about one token per character in real tokenizers) is estimated at a quarter
// of its cost. The estimator keeps the legacy formula as the default and adds, when enabled,
// per-script weights and a clamped correction learned from provider-reported usage.

/// Per-character weights, in thousandths of a token: about four ASCII characters per token, one
/// token per CJK character, and about two characters per token for other alphabetic scripts.
pub const WEIGHT_ASCII: u32 = 250;
pub const WEIGHT_LATIN_EXTENDED: u32 = 300;
pub const WEIGHT_ALPHABETIC: u32 = 500;
pub const WEIGHT_THAI: u32 = 600;
pub const WEIGHT_FULLWIDTH: u32 = 800;
pub const WEIGHT_CJK: u32 = 1_000;
pub const WEIGHT_EMOJI: u32 = 1_000;
/// Weight per UTF-8 byte for a script with no table entry.
pub const WEIGHT_UNKNOWN_BYTE: u32 = 250;

/// One character's weight in thousandths of a token.
pub fn char_weight(ch: char) -> u32 {
    let c = ch as u32;
    match c {
        // ASCII.
        0x00..=0x7F => WEIGHT_ASCII,
        // Latin-1 supplement and Latin extended.
        0x80..=0x24F => WEIGHT_LATIN_EXTENDED,
        // Combining marks, zero-width characters and variation selectors ride on their base.
        0x300..=0x36F | 0x200B..=0x200D | 0xFE00..=0xFE0F => 0,
        // Greek and Cyrillic.
        0x370..=0x52F => WEIGHT_ALPHABETIC,
        // Hebrew and Arabic.
        0x590..=0x6FF | 0x750..=0x77F => WEIGHT_ALPHABETIC,
        // Indic scripts.
        0x900..=0xDFF => WEIGHT_ALPHABETIC,
        // Thai and Lao.
        0xE00..=0xEFF => WEIGHT_THAI,
        // Han, Hiragana, Katakana, Hangul and CJK punctuation: about one token per character.
        0x1100..=0x11FF | 0x2E80..=0x303F | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xAC00..=0xD7AF | 0xF900..=0xFAFF => WEIGHT_CJK,
        // Emoji and pictographs.
        0x2600..=0x27BF | 0x1F000..=0x1FAFF => WEIGHT_EMOJI,
        // Halfwidth and fullwidth forms.
        0xFF00..=0xFFEF => WEIGHT_FULLWIDTH,
        // Any other script: fall back to bytes, four per token.
        _ => WEIGHT_UNKNOWN_BYTE * ch.len_utf8() as u32,
    }
}

/// Script-aware text estimate: weights are summed in thousandths and rounded up once, so
/// `token_estimate_script(a + b)` is within one token of the sum of the two estimates.
pub fn token_estimate_script(s: &str) -> u64 {
    script_milli(s).div_ceil(1_000) as u64
}

/// The exact weight sum, kept unrounded so a correction can be applied before rounding.
fn script_milli(s: &str) -> u128 {
    s.chars().map(|c| char_weight(c) as u128).sum()
}

/// The correction learned from provider-reported usage is clamped to this band, in thousandths:
/// never less than half, never more than twice, the measured/estimated ratio.
pub const CALIBRATION_MIN: u32 = 500;
pub const CALIBRATION_MAX: u32 = 2_000;
/// Weight of one new sample against the stored ratio (`(3 * old + sample) / 4`).
pub const CALIBRATION_DAMPING: u32 = 4;

/// How text and media are estimated for one request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenEstimator {
    /// Script-aware character weights instead of UTF-16 length / 4.
    pub script_aware: bool,
    /// Applied to every text estimate after the base formula, in thousandths (1000 = none).
    pub correction: u32,
    /// Media scales with its payload instead of the flat constants.
    pub media_scaled: bool,
    /// Cap for one media part: the model's declared input limit, 0 when unknown.
    pub media_cap: u64,
}

impl TokenEstimator {
    /// The original estimate, unchanged: UTF-16 length / 4 and the flat media constants.
    pub const LEGACY: TokenEstimator =
        TokenEstimator { script_aware: false, correction: 1_000, media_scaled: false, media_cap: 0 };

    /// Script-aware, media-sized, with an optional stored correction.
    pub fn calibrated(correction: u32, media_cap: u64) -> TokenEstimator {
        TokenEstimator {
            script_aware: true,
            correction: correction.clamp(CALIBRATION_MIN, CALIBRATION_MAX),
            media_scaled: true,
            media_cap,
        }
    }
}

/// Estimate one text. With script weights the exact sum is corrected before the single rounding,
/// so `estimate(a + b)` stays within one token of `estimate(a) + estimate(b)`.
pub fn estimate_text(estimator: TokenEstimator, text: &str) -> u64 {
    if estimator.script_aware {
        (script_milli(text) * estimator.correction as u128).div_ceil(1_000_000) as u64
    } else {
        ((token_estimate(text) as u128 * estimator.correction as u128).div_ceil(1_000)) as u64
    }
}

fn json_encode(v: &Value) -> String {
    rally_ai::json::encode(v)
}

/// Flat media constants, kept for mime-only content (a file tool result carries no payload) and
/// for the legacy estimator.
fn estimate_media(mime: &str) -> u64 {
    let t = mime.to_lowercase();
    if t.starts_with("image/") {
        IMAGE_TOKEN_ESTIMATE
    } else if t == "application/pdf" {
        PDF_TOKEN_ESTIMATE
    } else {
        0
    }
}

/// Extra tokens per payload byte above the floor, and the ceiling one attachment may claim: a
/// 20 MiB image read by the media ingest is not the same request as a 2 KiB icon.
pub const IMAGE_BYTES_PER_TOKEN: u64 = 8_192;
pub const PDF_BYTES_PER_TOKEN: u64 = 16_384;
pub const IMAGE_TOKEN_CEILING: u64 = 8_000;
pub const PDF_TOKEN_CEILING: u64 = 16_000;
/// Pixels per token for an image whose dimensions are known (the common tile estimate).
pub const IMAGE_PIXELS_PER_TOKEN: u64 = 750;

fn media_bytes(source: &rally_ai::media::MediaSource) -> u64 {
    use rally_ai::media::MediaSource;
    match source {
        MediaSource::Bytes { data, .. } => data.len() as u64,
        MediaSource::Base64 { data, .. } => data.len() as u64 * 3 / 4,
        MediaSource::Url { .. } | MediaSource::Ref { .. } => 0,
    }
}

/// One media part, by kind, payload size and (for images) dimensions, capped by the model's
/// declared input limit when known. Kinds without an estimate stay 0, as before.
pub fn estimate_media_part(estimator: TokenEstimator, media: &MediaPart) -> u64 {
    let mime = media.media.media_type();
    if !estimator.media_scaled {
        return estimate_media(&mime);
    }
    let t = mime.to_lowercase();
    let bytes = media_bytes(&media.media.source);
    let tokens = if t.starts_with("image/") {
        let sized = media.media.info.as_ref().and_then(|i| match (i.width, i.height) {
            (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some((w * h / IMAGE_PIXELS_PER_TOKEN as f64).ceil() as u64),
            _ => None,
        });
        sized
            .unwrap_or(IMAGE_TOKEN_ESTIMATE + bytes / IMAGE_BYTES_PER_TOKEN)
            .clamp(IMAGE_TOKEN_ESTIMATE, IMAGE_TOKEN_CEILING)
    } else if t == "application/pdf" {
        (PDF_TOKEN_ESTIMATE + bytes / PDF_BYTES_PER_TOKEN).min(PDF_TOKEN_CEILING)
    } else {
        0
    };
    if estimator.media_cap > 0 { tokens.min(estimator.media_cap) } else { tokens }
}

pub fn estimate_part(part: &ContentPart) -> u64 {
    estimate_part_with(TokenEstimator::LEGACY, part)
}

pub fn estimate_part_with(estimator: TokenEstimator, part: &ContentPart) -> u64 {
    match part {
        // An encrypted native compaction has no locally measurable size.
        ContentPart::Compaction(c) => estimate_text(estimator, c.text.clone().flatten().as_deref().unwrap_or("")),
        ContentPart::Effort(_) => 0,
        ContentPart::Text(t) => estimate_text(estimator, &t.text),
        ContentPart::Reasoning(r) => estimate_text(estimator, &r.text),
        ContentPart::Media(m) => estimate_media_part(estimator, m),
        ContentPart::ToolCall(c) => estimate_text(estimator, &format!("{}{}", c.name, json_encode(&c.input))),
        ContentPart::ToolResult(r) => match &r.result {
            ToolResultValue::Content(items) => items
                .iter()
                .map(|c| match c {
                    LlmToolContent::Text { text } => estimate_text(estimator, text),
                    LlmToolContent::File { mime, .. } => estimate_media(mime),
                })
                .sum(),
            ToolResultValue::Json(v) | ToolResultValue::Text(v) | ToolResultValue::Error(v) => match v {
                Value::String(s) => estimate_text(estimator, s),
                other => estimate_text(estimator, &json_encode(other)),
            },
        },
    }
}

pub fn estimate_message(message: &LlmMessage) -> u64 {
    estimate_message_with(TokenEstimator::LEGACY, message)
}

pub fn estimate_message_with(estimator: TokenEstimator, message: &LlmMessage) -> u64 {
    message.content.iter().map(|p| estimate_part_with(estimator, p)).sum()
}

/// Only what providers receive; `metadata` and `native` stay local.
pub fn estimate_tool(tool: &ToolEntry) -> u64 {
    estimate_tool_with(TokenEstimator::LEGACY, tool)
}

pub fn estimate_tool_with(estimator: TokenEstimator, tool: &ToolEntry) -> u64 {
    match tool {
        ToolEntry::Tool(t) => estimate_text(
            estimator,
            &format!("{}{}{}", t.name, t.description, json_encode(&Value::Object(t.input_schema.clone()))),
        ),
        ToolEntry::Namespace(n) => {
            estimate_text(estimator, &format!("{}{}", n.name, n.description.as_deref().unwrap_or("")))
                + n.tools.iter().map(|t| estimate_tool_with(estimator, t)).sum::<u64>()
        }
    }
}

/// `estimateRequest({system, tools, messages})`
pub fn estimate_request(system: &[SystemPart], tools: &[ToolEntry], messages: &[LlmMessage]) -> u64 {
    estimate_request_with(TokenEstimator::LEGACY, system, tools, messages)
}

pub fn estimate_request_with(
    estimator: TokenEstimator,
    system: &[SystemPart],
    tools: &[ToolEntry],
    messages: &[LlmMessage],
) -> u64 {
    system.iter().map(|p| estimate_text(estimator, &p.text)).sum::<u64>()
        + tools.iter().map(|t| estimate_tool_with(estimator, t)).sum::<u64>()
        + messages.iter().map(|m| estimate_message_with(estimator, m)).sum::<u64>()
}

fn estimate_llm_request(r: &LLMRequest) -> u64 {
    estimate_llm_request_with(TokenEstimator::LEGACY, r)
}

pub fn estimate_llm_request_with(estimator: TokenEstimator, r: &LLMRequest) -> u64 {
    estimate_request_with(estimator, &r.system, &r.tools, &r.messages)
}

/// One provider/model's measured/estimated ratio, persisted in rally's kv so it survives a
/// restart. The ratio is `measured / estimated` in thousandths, clamped to the calibration band.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Calibration {
    pub ratio: u32,
    #[serde(default)]
    pub samples: u64,
    /// The measured response last folded in, so one response is never counted twice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

/// Prefix of the kv key holding a calibration: `<prefix>:<provider>:<model>`.
pub const CALIBRATION_KEY: &str = "context.estimator.calibration";

pub fn calibration_key(provider: &str, model: &str) -> String {
    format!("{CALIBRATION_KEY}:{provider}:{model}")
}

/// The stored correction for one model, clamped to the band, or `None` before the first sample.
pub fn load_calibration(db: &rally_storage::Database, provider: &str, model: &str) -> Option<Calibration> {
    let value = db.kv_get(&calibration_key(provider, model)).ok().flatten()?;
    let calibration: Calibration = serde_json::from_value(value).ok()?;
    Some(Calibration { ratio: calibration.ratio.clamp(CALIBRATION_MIN, CALIBRATION_MAX), ..calibration })
}

/// Fold one measured/estimated pair into the stored ratio and persist it. `anchor` identifies the
/// measured response: folding the same one again is a no-op. A sample is damped against the
/// stored ratio so one odd request cannot swing it, and the result is clamped.
pub fn record_calibration(
    db: &rally_storage::Database,
    provider: &str,
    model: &str,
    estimated: u64,
    measured: u64,
    anchor: Option<&str>,
) -> Option<Calibration> {
    let previous = load_calibration(db, provider, model);
    if estimated == 0 || measured == 0 {
        return previous;
    }
    if anchor.is_some() && previous.as_ref().and_then(|p| p.anchor.as_deref()) == anchor {
        return previous;
    }
    let sample = ((measured as u128 * 1_000 / estimated as u128) as u32).clamp(CALIBRATION_MIN, CALIBRATION_MAX);
    let (ratio, samples) = match &previous {
        None => (sample, 1),
        Some(p) => (
            ((p.ratio as u64 * (CALIBRATION_DAMPING as u64 - 1) + sample as u64) / CALIBRATION_DAMPING as u64) as u32,
            p.samples + 1,
        ),
    };
    let calibration =
        Calibration { ratio: ratio.clamp(CALIBRATION_MIN, CALIBRATION_MAX), samples, anchor: anchor.map(str::to_string) };
    if let Ok(value) = serde_json::to_value(&calibration) {
        let _ = db.kv_set(&calibration_key(provider, model), &value);
    }
    Some(calibration)
}

/// HO-01: whether `context.estimator` selects the script-aware, calibrated estimate.
/// The default (and the documented rollback) is the legacy formula.
pub fn calibration_enabled(entries: &[rally_config::schema::Entry]) -> bool {
    rally_config::fold::context_estimator(entries) == rally_config::schema::ContextEstimator::Calibrated
}

/// `inputWindow`: the largest prompt the model takes, or 0 when unknown. Unknown limits are reported as 0, and an
/// unknown input limit falls back to the context window. The context window also holds the reply, so an input limit
/// above it, as some catalogs and config overrides report, cannot be used in full.
fn window(context: i64, input: Option<i64>) -> i64 {
    match input {
        Some(i) if i != 0 && context != 0 => i.min(context),
        Some(i) if i != 0 => i,
        _ => context,
    }
}

/// `calculateCeiling(limit, buffer)`: the largest request the model takes while leaving room for its reply:
/// `RESERVE_SHARE` of the window, or `RESERVE_MIN` when that is more. A window too small to give up
/// `RESERVE_MIN` keeps `RESERVE_SHARE`. `None` is +∞ (unknown window: auto compaction never triggers).
pub fn calculate_ceiling(context: i64, input: Option<i64>, buffer: Option<&CompactionBuffer>) -> Option<i64> {
    let window = window(context, input);
    if window <= 0 {
        return None;
    }
    // A buffer that leaves no room, such as one set for a larger model, is ignored.
    if let Some(tokens) = buffer.map(|b| b.tokens(window))
        && tokens < window
    {
        return Some(window - tokens);
    }
    let share = (window as f64 * RESERVE_SHARE).floor() as i64;
    Some(window - share.max(if window >= 2 * RESERVE_MIN { RESERVE_MIN } else { 0 }))
}

/// `summaryRoom`: the largest summary request that leaves `RESERVE_MIN` of the window for the summary, or less when
/// the request cannot generate that much (`output`, its output limit). Zero for an unknown window.
pub fn summary_room(context: i64, input: Option<i64>, output: Option<f64>) -> i64 {
    let output = output.unwrap_or(RESERVE_MIN as f64);
    (window(context, input) - (RESERVE_MIN as f64).min(output) as i64).max(0)
}

/// Another provider's count may describe a native window this model cannot replay, so only the current
/// provider's counts are trusted.
pub fn has_measured_prompt(message: &Message, model: &ModelRef) -> bool {
    let Message::Assistant(a) = message else { return false };
    a.model.provider_id == model.provider_id
        && a.error.is_none()
        && a.tokens.as_ref().is_some_and(|t| t.input + t.cache.read + t.cache.write > 0)
}

fn is_completed_compaction(message: &Message) -> bool {
    matches!(message, Message::Compaction(c) if matches!(c.status, CompactionStatus::Completed { .. }))
}

/// History loads from the latest completed compaction, so a previous one is always the first message.
pub fn previous_compaction(messages: &[Message]) -> Option<&Message> {
    messages.first().filter(|m| is_completed_compaction(m))
}

fn previous_summary(m: &Message) -> Option<&str> {
    match m {
        Message::Compaction(c) => match &c.status {
            CompactionStatus::Completed { summary, .. } => Some(summary.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// What `estimatePrompt` needs from a loaded context: the history, the model, and the system
/// parts, tool definitions and trailing messages of the request being estimated.
pub struct PromptView<'a> {
    pub messages: &'a [Message],
    pub model: ModelRef,
    pub provider_metadata_key: String,
    pub input_modalities: &'a [String],
    /// The request's system parts, exactly as assembled.
    pub system: &'a [SystemPart],
    pub tools: &'a [ToolEntry],
    /// Messages the request appends after the lowered history (the step-limit assistant message).
    pub tail: &'a [LlmMessage],
    /// The agent the request belongs to: a response measured by another agent is not an anchor.
    pub agent: Option<&'a str>,
    /// Which measured responses may anchor the estimate.
    pub anchor: AnchorPolicy,
    pub estimator: TokenEstimator,
}

/// What makes a measured response an anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorPolicy {
    /// Provider, model, variant and agent all match: every one of them shapes the request, so a
    /// count from another one describes a different request.
    Request,
    /// The provider matches: for the context-size checks an older measurement of the same
    /// conversation is still a useful lower bound, and refusing it would hide a large context.
    Context,
}

/// A measured response is an anchor only under the policy's rule.
fn is_anchor(message: &Message, model: &ModelRef, agent: Option<&str>, policy: AnchorPolicy) -> bool {
    let Message::Assistant(a) = message else { return false };
    has_measured_prompt(message, model)
        && match policy {
            AnchorPolicy::Request => {
                a.model.id == model.id && a.model.variant == model.variant && agent.map_or(true, |id| a.agent == id)
            }
            AnchorPolicy::Context => true,
        }
}

/// `estimatePrompt`: `measured` is what the provider reported at the latest response, `estimated` is the text since.
pub fn estimate_prompt_view(view: &PromptView) -> (u64, u64) {
    let anchor_index = view.messages.iter().rposition(|m| is_anchor(m, &view.model, view.agent, view.anchor));
    let anchor = anchor_index.map(|i| &view.messages[i]);
    let slice = &view.messages[anchor_index.unwrap_or(0)..];
    let mut sent = crate::lower::to_llm_messages(slice, &view.model, Some(&view.provider_metadata_key));
    crate::prompt::unsupported_parts(&mut sent, view.input_modalities, "");
    crate::prompt::bound_images(&mut sent);
    // The request's own tail is already final: it is appended after both filters.
    sent.extend(view.tail.iter().cloned());
    // The anchor's usage covers its own output, but not its local tool results, which the provider never saw.
    let anchor_id = anchor.map(|a| a.id().to_string());
    let unmeasured: Vec<LlmMessage> = match &anchor_id {
        Some(id) => sent.into_iter().filter(|m| m.role != Role::Assistant || m.id.as_deref() != Some(id.as_str())).collect(),
        None => sent,
    };
    let tokens = match anchor {
        Some(Message::Assistant(a)) => a.tokens.clone(),
        _ => None,
    };
    let Some(t) = tokens else {
        return (0, estimate_request_with(view.estimator, view.system, view.tools, &unmeasured));
    };
    (
        t.input + t.cache.read + t.cache.write + t.output + t.reasoning,
        unmeasured.iter().map(|m| estimate_message_with(view.estimator, m)).sum(),
    )
}

// ---------------------------------------------------------------------------------------------
// Split + text rendering
// ---------------------------------------------------------------------------------------------

/// `oldestToDrop`: walk from the newest item accumulating sizes while `total + size <= budget`; returns the
/// index of the first kept item.
pub fn oldest_to_drop<T>(items: &[T], size: impl Fn(&T) -> u64, budget: i64) -> usize {
    let mut total: i64 = 0;
    let mut start = items.len();
    while start > 0 {
        let next = total.saturating_add(size(&items[start - 1]) as i64);
        if next > budget {
            break;
        }
        total = next;
        start -= 1;
    }
    start
}

fn serialize_llm_tool_content(content: &[LlmToolContent]) -> String {
    content
        .iter()
        .map(|item| match item {
            LlmToolContent::Text { text } => text.clone(),
            LlmToolContent::File { mime, name, .. } => match name {
                None => format!("[Attached {mime}]"),
                Some(n) => format!("[Attached {mime}: {n}]"),
            },
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `splitConversation`: the newest messages within `keep` tokens, from `keep_id` on, are kept verbatim beside
/// the summary.
#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    pub keep_id: Option<String>,
}

struct Entry {
    index: usize,
    text: String,
    user: bool,
}

/// `None` when there is nothing to compact.
pub fn split_conversation(messages: &[Message], keep: u64) -> Option<Split> {
    let entries: Vec<Entry> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| !crate::history::is_reload_artifact(m))
        .filter_map(|(index, m)| {
            let text = message_to_text(m);
            (!text.is_empty()).then(|| Entry { index, text, user: matches!(m, Message::User { .. }) })
        })
        .collect();
    // Nothing but a checkpoint (and its reload artifacts): there is no new conversation to
    // summarize, and re-summarizing the checkpoint would only churn.
    if entries.is_empty() || entries.iter().all(|e| matches!(messages[e.index], Message::Compaction(_))) {
        return None;
    }
    let previous_recent = previous_compaction(messages).is_some_and(|p| !kept(p).is_empty());
    let first = entries.get(recent_start(&entries, keep, previous_recent));
    Some(Split { keep_id: first.map(|e| messages[e.index].id().to_string()) })
}

fn recent_start(entries: &[Entry], keep: u64, previous_recent: bool) -> usize {
    // Drop the oldest entries until the rest fit the allowance, but always keep the newest one.
    let dropped = oldest_to_drop(entries, |e| token_estimate(&e.text), keep as i64).min(entries.len() - 1);
    // Start at a user message so an assistant's tool calls and results stay together.
    let user_boundary = entries.iter().enumerate().rposition(|(i, e)| i <= dropped && e.user);
    if let Some(b) = user_boundary.filter(|b| *b > 0) {
        return b;
    }
    // Everything fits. Keep only the latest exchange rather than duplicating the whole conversation beside the summary.
    if let Some(l) = entries.iter().rposition(|e| e.user).filter(|l| *l > 0) {
        return l;
    }
    // One exchange, nothing older. Summarize it all and keep nothing, unless a previous summary already
    // kept recent text, in which case keep everything and summarize only the summary before it.
    if previous_recent { 0 } else { entries.len() }
}

/// `withoutTail`: the request without the retained tail, which starts at the message with ID `from`.
pub fn without_tail(request: &LLMRequest, from: Option<&str>) -> LLMRequest {
    let index = from.and_then(|from| request.messages.iter().position(|m| m.id.as_deref() == Some(from)));
    let mut out = request.clone();
    if let Some(index) = index {
        out.messages.truncate(index);
    }
    out
}

/// `clip`: `value` cut to `TRANSCRIPT_CLIP` characters from its start and end, never splitting a surrogate pair.
pub fn clip(value: &str) -> String {
    if js_len(value) <= TRANSCRIPT_CLIP {
        return value.to_string();
    }
    let chars: Vec<char> = value.chars().collect();
    if chars.len() <= TRANSCRIPT_CLIP {
        return value.to_string();
    }
    let half = TRANSCRIPT_CLIP / 2;
    let omitted = chars.len() - TRANSCRIPT_CLIP;
    let head: String = chars[..half].iter().collect();
    let tail: String = chars[chars.len() - half..].iter().collect();
    format!("{head}\n[… {omitted} characters omitted …]\n{tail}")
}

/// `flattenMessage(message, level)`: one request message as transcript lines at a shortening level. Empty for
/// what that level leaves out.
pub fn flatten_message(message: &LlmMessage, level: usize) -> String {
    if message.role == Role::System || level == OMITTED {
        return String::new();
    }
    if level >= USER_ONLY && message.role != Role::User {
        return String::new();
    }
    message
        .content
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text(t) => {
                if t.text.is_empty() {
                    return None;
                }
                let text = if level >= USER_ONLY { clip(&t.text) } else { t.text.clone() };
                Some(format!("[{}]: {text}", if message.role == Role::User { "User" } else { "Assistant" }))
            }
            _ if level >= USER_ONLY => None,
            ContentPart::Media(m) => Some(format!("[{} omitted]", m.media.media_type())),
            ContentPart::ToolCall(c) => {
                let input = json_encode(&c.input);
                Some(format!("[Assistant tool call]: {}({})", c.name, if level >= OUTPUTS_REMOVED { clip(&input) } else { input }))
            }
            ContentPart::ToolResult(r) => {
                let label = if matches!(r.result, ToolResultValue::Error(_)) { "Tool error" } else { "Tool result" };
                if level >= OUTPUTS_REMOVED {
                    return Some(format!("[{label} omitted]"));
                }
                let output = match &r.result {
                    ToolResultValue::Content(items) => serialize_llm_tool_content(items),
                    ToolResultValue::Json(v) | ToolResultValue::Text(v) | ToolResultValue::Error(v) => match v {
                        Value::String(s) => s.clone(),
                        other => json_encode(other),
                    },
                };
                Some(format!("[{label}]: {}", if level >= OUTPUTS_CLIPPED { clip(&output) } else { output }))
            }
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn note(omitted: usize) -> String {
    if omitted == 0 {
        String::new()
    } else {
        format!("[{omitted} older {} omitted]\n\n", if omitted == 1 { "exchange" } else { "exchanges" })
    }
}

// ---------------------------------------------------------------------------------------------
// HO-13: deterministic tool-result pruning before summarization
// ---------------------------------------------------------------------------------------------

/// Tool results in the newest this-many user turns are never pruned: the task in flight needs them.
pub const PRUNE_PROTECTED_USER_TURNS: usize = 2;
/// A tool result at or under this many code points is left alone.
pub const PRUNE_MIN_CHARS: usize = 4_000;
/// What a pruned tool result keeps, head and tail together, in code points.
pub const PRUNE_KEEP_CHARS: usize = 2_000;
/// Share of the kept text taken from the head; the rest is the tail.
pub const PRUNE_HEAD_SHARE: f64 = 0.6;

/// `compaction.prune_tool_results` (default on): whether the summary request sees the pruned view.
/// See [`Settings::prune_tool_results`].

/// One tool result replaced in the pruned view (never in storage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pruned {
    /// The tool call id: the original is still in the session under it.
    pub tool: String,
    pub name: String,
    /// Code points of the original result text.
    pub original: usize,
    /// Code points kept, head and tail together.
    pub kept: usize,
    /// The saved full-output file the result's own marker named, when it named one.
    pub saved: Option<String>,
}

/// The marker a pruned tool result carries.
pub fn prune_marker(name: &str, kept: usize, original: usize, saved: Option<&str>) -> String {
    let path = match saved {
        Some(path) => format!("; full output at {path}"),
        None => String::new(),
    };
    format!("… [tool result pruned: {name}, kept {kept} of {original} chars{path}] …")
}

/// The path a tool-output marker named (`full output saved to <path>`), if any.
pub fn saved_output_path(text: &str) -> Option<String> {
    let start = text.find("full output saved to ")? + "full output saved to ".len();
    let rest = &text[start..];
    let end = rest.find([']', '\n']).unwrap_or(rest.len());
    let path = rest[..end].trim();
    (!path.is_empty()).then(|| path.to_string())
}

/// The text of a tool result entry, joined.
fn tool_content_text(content: &[ToolContent]) -> String {
    content
        .iter()
        .filter_map(|item| match item {
            ToolContent::Text { text } => Some(text.as_str()),
            ToolContent::File { .. } => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replace an oversized result's text with head, marker and tail, keeping its file entries.
fn prune_content(name: &str, content: &[ToolContent]) -> Option<(Vec<ToolContent>, Pruned)> {
    let text = tool_content_text(content);
    let original = text.chars().count();
    if original <= PRUNE_MIN_CHARS {
        return None;
    }
    let saved = saved_output_path(&text);
    let kept = PRUNE_KEEP_CHARS.min(original);
    let head_len = (kept as f64 * PRUNE_HEAD_SHARE).floor() as usize;
    let tail_len = kept - head_len;
    let chars: Vec<char> = text.chars().collect();
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len() - tail_len..].iter().collect();
    let marker = prune_marker(name, kept, original, saved.as_deref());
    let pruned = format!("{head}\n{marker}\n{tail}");
    let mut out: Vec<ToolContent> = Vec::with_capacity(content.len());
    let mut placed = false;
    for item in content {
        match item {
            ToolContent::Text { .. } if placed => {}
            ToolContent::Text { .. } => {
                placed = true;
                out.push(ToolContent::Text { text: pruned.clone() });
            }
            other => out.push(other.clone()),
        }
    }
    Some((out, Pruned { tool: String::new(), name: name.into(), original, kept, saved }))
}

/// HO-13: the deterministic pruned view of `messages` for the summary request. Tool results older
/// than the newest [`PRUNE_PROTECTED_USER_TURNS`] user turns, not referenced by a checkpoint's
/// `metadata.keepID`, have oversized text replaced by head, marker and tail. Tool call entries are
/// never removed, so call/result pairing is intact, and `messages` itself is never modified: the
/// stored evidence stays whole.
pub fn prune_tool_results(messages: &[Message]) -> (Vec<Message>, Vec<Pruned>) {
    let cutoff = {
        let users: Vec<usize> = messages.iter().enumerate().filter(|(_, m)| matches!(m, Message::User { .. })).map(|(i, _)| i).collect();
        match users.len().checked_sub(PRUNE_PROTECTED_USER_TURNS) {
            Some(i) => users[i],
            None => 0,
        }
    };
    let keep: std::collections::HashSet<&str> = messages
        .iter()
        .filter_map(|m| match m {
            Message::Compaction(c) => c.metadata.as_ref().and_then(|md| md.get("keepID")).and_then(Value::as_str),
            _ => None,
        })
        .collect();
    let mut cuts = Vec::new();
    let mut out = Vec::with_capacity(messages.len());
    for (index, message) in messages.iter().enumerate() {
        let Message::Assistant(assistant) = message else {
            out.push(message.clone());
            continue;
        };
        if index >= cutoff || keep.contains(assistant.id.as_str()) {
            out.push(message.clone());
            continue;
        }
        let mut changed = false;
        let mut content = Vec::with_capacity(assistant.content.len());
        for part in &assistant.content {
            match part {
                AssistantContent::Tool { id, name, state, .. } => {
                    let result = match state {
                        ToolState::Completed { content, .. } => Some(content),
                        ToolState::Error { content, .. } => content.as_ref(),
                        _ => None,
                    };
                    match result.and_then(|content| prune_content(name, content)) {
                        Some((pruned, mut cut)) => {
                            cut.tool = id.clone();
                            cuts.push(cut);
                            changed = true;
                            let mut entry = part.clone();
                            if let AssistantContent::Tool { state, .. } = &mut entry {
                                match state {
                                    ToolState::Completed { content, .. } => *content = pruned,
                                    ToolState::Error { content, .. } => *content = Some(pruned),
                                    _ => {}
                                }
                            }
                            content.push(entry);
                        }
                        None => content.push(part.clone()),
                    }
                }
                other => content.push(other.clone()),
            }
        }
        if changed {
            let mut pruned = assistant.clone();
            pruned.content = content;
            out.push(Message::Assistant(pruned));
        } else {
            out.push(message.clone());
        }
    }
    (out, cuts)
}

/// `flattenAndDropOldest(request, context, target)`: history that has to change is sent as text:
/// `[previous compaction][transcript]`, the conversation since that compaction as one text message. A previous
/// summary always stays in front, while its verbatim recent part becomes the oldest transcript entry; a previous
/// native window stays exactly as the provider made it. The transcript has no tool definitions and leaves out
/// reasoning, media, and instruction updates.
///
/// When the whole transcript does not fit `target` (`None` = +∞), exchanges are shortened oldest first, one level
/// at a time (see [`flatten_message`]): every exchange reaches a level before any reaches the next, and whole
/// exchanges are omitted only as a last resort. The newest exchange is never omitted; `None` when the transcript
/// cannot fit even so.
pub fn flatten_and_drop_oldest(
    request: &LLMRequest,
    messages: &[Message],
    model: &ModelRef,
    target: Option<i64>,
) -> Option<LLMRequest> {
    let previous = previous_compaction(messages);
    let end = request
        .messages
        .iter()
        .rposition(|m| {
            (previous.is_some() && m.id.as_deref() == previous.map(Message::id))
                || m.content.iter().any(|p| matches!(p, ContentPart::Compaction(_)))
        })
        .map(|i| i + 1)
        .unwrap_or(0);
    let summary = previous.filter(|p| !is_native_compaction(p));
    // The previous summary is rebuilt from storage with its recent part removed.
    let lead: Vec<LlmMessage> = match summary {
        Some(Message::Compaction(c)) => {
            let mut c = c.clone();
            c.metadata.get_or_insert_with(Default::default).insert("recent".into(), Value::String(String::new()));
            crate::lower::to_llm_messages(&[Message::Compaction(c)], model, None)
        }
        _ => request.messages[..end].to_vec(),
    };
    let recent = summary.map(kept).unwrap_or("");

    // A user message and everything after it, up to the next one, is one exchange. Each is rendered at every
    // level once. The previous summary's recent part is already shortened text: whole until it is omitted.
    let mut exchanges: Vec<[String; 5]> = Vec::new();
    if !recent.is_empty() {
        exchanges.push(TRANSCRIPT_LEVELS.map(|level| if level == OMITTED { String::new() } else { recent.to_string() }));
    }
    let mut groups: Vec<Vec<&LlmMessage>> = Vec::new();
    for message in &request.messages[end..] {
        match groups.last_mut() {
            Some(group) if message.role != Role::User => group.push(message),
            _ => groups.push(vec![message]),
        }
    }
    for group in groups {
        let renders = TRANSCRIPT_LEVELS.map(|level| {
            group.iter().map(|m| flatten_message(m, level)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
        });
        if !renders[0].is_empty() {
            exchanges.push(renders);
        }
    }
    if exchanges.is_empty() {
        return None;
    }
    let size = |text: &str| -> i64 { if text.is_empty() { 0 } else { token_estimate(text) as i64 + 1 } };
    // Room for the longest possible note is set aside before choosing what to keep.
    let room = target.map(|t| {
        t - estimate_request(&request.system, &[], &lead) as i64 - token_estimate(&note(exchanges.len())) as i64
    });
    let over = |total: i64| room.is_some_and(|room| total > room);

    let mut levels = vec![0usize; exchanges.len()];
    let mut total: i64 = exchanges.iter().map(|r| size(&r[0])).sum();
    let newest = exchanges.len() - 1;
    for &level in &TRANSCRIPT_LEVELS[1..] {
        let mut index = 0;
        while index < exchanges.len() && over(total) {
            // The newest exchange is what the summary most needs; it is shortened but never left out.
            if !(index == newest && exchanges[index][level].is_empty()) {
                total += size(&exchanges[index][level]) - size(&exchanges[index][levels[index]]);
                levels[index] = level;
            }
            index += 1;
        }
    }
    if over(total) {
        return None;
    }
    // Includes exchanges with no user text, which are already gone at `USER_ONLY`.
    let omitted = levels.iter().enumerate().filter(|(i, level)| exchanges[*i][**level].is_empty()).count();
    let text = exchanges
        .iter()
        .zip(&levels)
        .map(|(renders, level)| renders[*level].as_str())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut out = request.clone();
    out.tools = vec![];
    let mut msgs = lead;
    msgs.push(LlmMessage::user_text(format!("{}{text}", note(omitted))));
    out.messages = msgs;
    Some(out)
}

/// `fitOutput`: `prepare` sizes the output limit for a request of `budget` tokens, but `deliver` can send a
/// larger one when it cannot shrink the conversation further. Lower the limit to the room the request being sent
/// leaves in the window. The limit leaves the same margin for a low estimate that primary requests do, but a
/// summary still gets up to `SUMMARY_OUTPUT_FLOOR` of the room left without the margin. `size` is the request's
/// measured size (`(measured, estimated)`), when known; else its character estimate.
pub fn fit_output(mut request: LLMRequest, limit_output: u64, limit_context: u64, size: Option<(u64, u64)>) -> LLMRequest {
    let Some(current) = request.generation.as_ref().and_then(|g| g.max_tokens) else { return request };
    let input = size.unwrap_or_else(|| (0, estimate_llm_request(&request)));
    let margin = crate::prompt::output_limit(limit_output, limit_context, Some(input), 0.0);
    let floor = SUMMARY_OUTPUT_FLOOR.min(crate::prompt::output_limit(limit_output, limit_context, Some((input.0 + input.1, 0)), 0.0));
    let max_tokens = current.min(margin.max(floor) as f64);
    if max_tokens == current {
        return request;
    }
    if let Some(g) = request.generation.as_mut() {
        g.max_tokens = Some(max_tokens);
    }
    request
}

// ---------------------------------------------------------------------------------------------
// Engine integration
// ---------------------------------------------------------------------------------------------

fn costs(model: &ResolvedModel) -> Vec<crate::usage::Cost> {
    model
        .cost()
        .iter()
        .map(|c| crate::usage::Cost {
            tier_size: c.tier.as_ref().map(|t| t.size.max(0) as u64),
            input: c.input,
            output: c.output,
            cache_read: c.cache.read,
            cache_write: c.cache.write,
        })
        .collect()
}

fn metadata_key(model: &ResolvedModel) -> String {
    model
        .language_model
        .route
        .provider_metadata_key
        .clone()
        .unwrap_or_else(|| model.language_model.provider.clone())
}

/// `estimatePrompt` for a caller that has no assembled request: the system parts are built the
/// same way the request builds them, and `tools` are counted as given. The request path itself
/// uses [`estimate_prompt_request`], so it counts exactly what it sends.
pub fn estimate_prompt(loaded: &Loaded, tools: &[ToolEntry]) -> (u64, u64) {
    let names: Vec<&str> = tools.iter().map(ToolEntry::name).collect();
    let model = &loaded.resolved;
    let system: Vec<SystemPart> = crate::prompt::system_parts(
        loaded.sel.agent.system.as_deref(),
        &names,
        &crate::prompt::ModelIdentity::of(&model.model),
        &loaded.initial,
    )
    .into_iter()
    .map(SystemPart::text)
    .collect();
    let model_ref = model.model_ref();
    estimate_prompt_view(&PromptView {
        messages: &loaded.messages,
        model: model_ref,
        provider_metadata_key: metadata_key(model),
        input_modalities: &model.capabilities().input,
        system: &system,
        tools,
        tail: &[],
        agent: None,
        // The context-size semantics of this entry point predate the request path: any count
        // from this provider still bounds the conversation.
        anchor: AnchorPolicy::Context,
        estimator: TokenEstimator::LEGACY,
    })
}

/// The estimate for an assembled request: the request's own system parts, tools and messages are
/// what is counted, so the estimate describes what is sent instead of a parallel reconstruction.
/// Returns `(measured, estimated, anchored)`; when anchored, `measured` is the provider's count
/// for the prefix and `estimated` is the rest of this request after the anchor.
pub fn estimate_prompt_request(loaded: &Loaded, request: &LLMRequest, estimator: TokenEstimator) -> (u64, u64, bool) {
    estimate_prompt_request_with(loaded, request, estimator, AnchorPolicy::Request)
}

/// [`estimate_prompt_request`] with an explicit anchor policy: the request path is strict, the
/// context-size checks keep the provider-level anchor.
pub fn estimate_prompt_request_with(
    loaded: &Loaded,
    request: &LLMRequest,
    estimator: TokenEstimator,
    policy: AnchorPolicy,
) -> (u64, u64, bool) {
    let model = loaded.resolved.model_ref();
    let key = metadata_key(&loaded.resolved);
    let anchor = loaded.messages.iter().rposition(|m| is_anchor(m, &model, Some(&loaded.sel.agent.id), policy));
    // The request is a lowering of the same history plus a tail: everything past the history's
    // lowered length is the tail (the step-limit message), which the view appends verbatim.
    let history_len = crate::lower::to_llm_messages(&loaded.messages, &model, Some(&key)).len();
    let tail = &request.messages[history_len.min(request.messages.len())..];
    let (measured, estimated) = estimate_prompt_view(&PromptView {
        messages: &loaded.messages,
        model,
        provider_metadata_key: key,
        input_modalities: &loaded.resolved.capabilities().input,
        system: &request.system,
        tools: &request.tools,
        tail,
        agent: Some(&loaded.sel.agent.id),
        anchor: policy,
        estimator,
    });
    (measured, estimated, anchor.is_some())
}

enum Fail {
    /// A reply or condition that cannot be used; never retried.
    Failure(SessionError),
    /// A provider error, handled by `deliver`.
    Ai(AIError),
    Defect(anyhow::Error),
}

impl From<anyhow::Error> for Fail {
    fn from(e: anyhow::Error) -> Self {
        Fail::Defect(e)
    }
}

fn failure(kind: &str, message: &str) -> Fail {
    Fail::Failure(SessionError::new(kind, message))
}

/// A summary fills `text`, and references the messages it keeps verbatim with `metadata.keepID`; history
/// rebuilds their text from that. A native compaction fills `native.messages` with its replacement window.
struct Res {
    text: String,
    native: Option<Metadata>,
    metadata: Option<Metadata>,
}

struct Streamed {
    text: String,
}

/// The harness-filled part of a structured checkpoint, decided before the model answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointPlan {
    /// The verbatim user section.
    pub verbatim: String,
    /// Why the checkpoint is degraded before its reply is even parsed (omitted messages, pruned
    /// tool results): information the model-visible checkpoint no longer carries.
    pub degraded: Vec<String>,
}

enum Mode {
    /// `checkpoint`: the harness-filled plan for a structured summary (HO-14/HO-16), `None` for
    /// the legacy free-form summary.
    Summary { prompt: String, checkpoint: Option<CheckpointPlan> },
    Native,
}

/// The metadata a checkpoint carries: `degraded` plus the reasons, when anything was lost. The
/// rows stay in rally.db; the flag says the model-visible checkpoint may be incomplete.
pub fn checkpoint_metadata(text: &str, plan: Option<&CheckpointPlan>, nudged: bool) -> Metadata {
    let mut reasons: Vec<String> = plan.map(|p| p.degraded.clone()).unwrap_or_default();
    let parsed = parse_checkpoint(text);
    if !parsed.missing.is_empty() {
        reasons.push(format!("missing headings: {}", parsed.missing.join(", ")));
    }
    if nudged {
        reasons.push("the schema reminder was needed".into());
    }
    let mut metadata = Metadata::new();
    if !reasons.is_empty() {
        metadata.insert("degraded".into(), Value::Bool(true));
        metadata.insert("degradedReasons".into(), Value::Array(reasons.into_iter().map(Value::String).collect()));
    }
    metadata
}

/// A summary reply as the result: for a structured checkpoint, the model's sections plus the
/// harness-filled verbatim user block, flagged in `metadata` when anything was lost.
fn checkpoint_result(reply: &str, plan: Option<CheckpointPlan>, nudged: bool) -> Res {
    let Some(plan) = plan else {
        return Res { text: reply.to_string(), native: None, metadata: None };
    };
    let text = finish_checkpoint(reply, &plan.verbatim);
    let metadata = checkpoint_metadata(&text, Some(&plan), nudged);
    Res { text, native: None, metadata: (!metadata.is_empty()).then_some(metadata) }
}

/// A summary run off the critical path: it covers only `messages`, streams no deltas, and bills into `usage`.
struct Background {
    messages: Vec<Message>,
    usage: Arc<Mutex<Vec<(f64, TokenUsage)>>>,
}

/// A background summary of everything before `keep_id`, held until automatic compaction is due.
pub struct Precomputed {
    first_id: Option<String>,
    keep_id: String,
    /// The longest tail since `keep_id` that compaction still accepts beside this summary.
    tail_limit: i64,
    /// Background summaries that failed since the last compaction, this one included once it has.
    failures: u32,
    usage: Arc<Mutex<Vec<(f64, TokenUsage)>>>,
    /// 0 running, 1 succeeded, 2 failed.
    state: Arc<AtomicU8>,
    task: tokio::task::JoinHandle<Result<Res, Fail>>,
    /// HO-18: why the summarized range was shrunk for a smaller summary model, if it was.
    shrink: Option<String>,
}

impl Precomputed {
    /// Stops the background work (`Fiber.interrupt`).
    pub fn cancel(&self) {
        self.task.abort();
    }
}

/// Aborts a held summary that is dropped while waited for (an interrupted compaction).
struct AbortOnDrop(tokio::task::JoinHandle<Result<Res, Fail>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// `heldIndex`: where the messages kept beside a held summary start, or `None` when the summary no longer describes
/// this conversation: a compaction or revert since replaced its start. A summary is plain text, so a model or
/// instructions change keeps it (2.3.1).
fn held_index(held: &Precomputed, messages: &[Message]) -> Option<usize> {
    if held.first_id.as_deref() != messages.first().map(Message::id) {
        return None;
    }
    messages.iter().position(|m| m.id() == held.keep_id)
}

/// `tailTokens`: estimated text a swapped-in summary keeps verbatim, every message from `index` on.
fn tail_tokens(messages: &[Message], index: usize) -> i64 {
    let text: Vec<String> = messages[index..].iter().map(message_to_text).filter(|t| !t.is_empty()).collect();
    token_estimate(&text.join("\n\n")) as i64
}

/// `tailLimit(budget)`
fn tail_limit(budget: i64) -> i64 {
    (budget as f64 * PRECOMPUTED_TAIL_SHARE).floor() as i64
}

/// `promptTokens(tokens)`: everything the provider read for a prompt.
fn prompt_tokens(tokens: &rally_schema::TokenUsage) -> u64 {
    tokens.input + tokens.cache.read + tokens.cache.write
}

/// `cacheLifetime(ttl)`: milliseconds a prompt cache entry lives, from a `cache.ttl` such as "5m" or "1h".
pub fn cache_lifetime(ttl: Option<&str>) -> i64 {
    let parsed = ttl.and_then(|ttl| {
        let digits = ttl.find(|c: char| !c.is_ascii_digit()).filter(|end| *end > 0)?;
        let unit = match &ttl[digits..] {
            "ms" => 1,
            "s" => 1_000,
            "m" => 60_000,
            "h" => 3_600_000,
            "d" => 86_400_000,
            _ => return None,
        };
        // `Number(match[1])`: a huge count is a float, never an overflow.
        Some((ttl[..digits].parse::<f64>().ok()? * unit as f64).min(i64::MAX as f64) as i64)
    });
    parsed.unwrap_or(CACHE_LIFETIME)
}

/// The conversation as the runner would send it, after request hooks (`Prepared`).
struct Prepared {
    request: LLMRequest,
    /// The `session.http.*` middleware.
    http: Option<Arc<dyn HttpHook>>,
    /// A compaction hook supplied the summary itself, so no model call happens.
    result: Option<String>,
}

struct Run<'a> {
    engine: &'a Engine,
    loaded: &'a Loaded,
    /// The model the compaction runs on (the compaction agent's model, or the session's).
    model: &'a ResolvedModel,
    trigger: &'a Trigger,
    session_id: String,
    cancel: CancellationToken,
    /// Each model call is billed as soon as it finishes; the compaction's message shows the total.
    spent: Mutex<Option<(f64, TokenUsage)>>,
    /// A background summary (`precompute`).
    background: Option<Background>,
    /// HO-37: a stable id for this run's accounting record.
    request_id: String,
    /// HO-37: the accounting record, filled where values are known and stored when the run ends.
    /// It is one record per compaction run (not per model send): `retry.attempt` is the number of
    /// sends it sums.
    accounting: Mutex<Option<crate::publisher::RequestAccounting>>,
    /// Model sends made by this run, for the record's attempt count.
    sends: Mutex<u32>,
    /// HO-37: spend this run took from a held background summary. That request already wrote its
    /// own record, so the consuming compaction subtracts it instead of counting it twice.
    reused: Mutex<Option<(f64, TokenUsage)>>,
}

impl Run<'_> {
    /// The messages the summary covers.
    fn messages(&self) -> &[Message] {
        self.background.as_ref().map(|b| b.messages.as_slice()).unwrap_or(&self.loaded.messages)
    }

    fn add_spent(&self, cost: f64, tokens: &TokenUsage) {
        let mut g = self.spent.lock();
        match g.as_mut() {
            Some((c, t)) => {
                *c += cost;
                t.add(tokens);
            }
            None => *g = Some((cost, tokens.clone())),
        }
    }

    fn spend(&self, cost: f64, tokens: TokenUsage) -> anyhow::Result<()> {
        *self.sends.lock() += 1;
        match &self.background {
            // A background summary keeps its own total until a compaction takes it.
            Some(background) => background.usage.lock().push((cost, tokens.clone())),
            None => self.add_spent(cost, &tokens),
        }
        // A held background summary is its own bucket (`precompute`); a compaction that applies it is not.
        let source = if self.background.is_some() { "precompute" } else { "compaction" };
        let model = self.model.model_ref();
        self.engine.app.bus.commit_one(SessionEvent::UsageRecorded {
            session_id: self.session_id.clone(),
            source: source.into(),
            cost,
            tokens,
            provider_id: Some(model.provider_id),
            model_id: Some(model.id),
            // The serving credential is chosen per request by the router/scheduler; this run does
            // not know it, and a guess would be worse than an unattributed label.
            credential_label: None,
        })?;
        Ok(())
    }

    /// HO-37: finish and store this run's accounting record. The totals are the run's own spend
    /// (every summary request it made), so a retried or shrunk request is counted once.
    fn finish_accounting(&self, status: crate::publisher::RequestStatus) {
        use crate::publisher::{Measurement, TokenAccounting};
        let Some(mut record) = self.accounting.lock().take() else { return };
        let total = match &self.background {
            Some(background) => {
                let usage = background.usage.lock();
                if usage.is_empty() {
                    None
                } else {
                    let mut cost = 0.0;
                    let mut tokens = TokenUsage::default();
                    for (c, t) in usage.iter() {
                        cost += *c;
                        tokens.add(t);
                    }
                    Some((cost, tokens))
                }
            }
            None => *self.spent.lock(),
        };
        // A reused background summary was already recorded by its own run.
        let total = match (&*self.reused.lock(), total) {
            (Some((reused_cost, reused_tokens)), Some((cost, tokens))) if self.background.is_none() => {
                Some(((cost - reused_cost).max(0.0), subtract_tokens(&tokens, reused_tokens)))
            }
            _ => total,
        };
        match total {
            Some((cost, tokens)) => {
                let catalog = crate::usage::calculate_cost(&costs(self.model), &tokens);
                let (cost, source) = crate::publisher::classify_cost(Some(cost), Some(catalog));
                record.tokens = TokenAccounting::reported(&tokens);
                record.estimate.measured_prompt =
                    Measurement::Reported(crate::publisher::prompt_tokens(&tokens));
                record.cost = cost;
                record.pricing = source;
                record.catalog_cost = Measurement::Estimated(catalog);
            }
            // No usage was recorded: UNKNOWN, never zero.
            None => record.tokens = TokenAccounting::unknown(),
        }
        // One record per compaction run, so the attempt count is the number of model sends it
        // sums (a nudge retry or a shrink retry is another send, not another record). The record
        // says so: `per_send` is false, so a reader never mistakes it for one request.
        record.retry.attempt = (*self.sends.lock()).max(1);
        record.coverage.per_send = false;
        record.finish(status, rally_schema::id::now_ms());
        if rally_config::fold::request_accounting(&self.loaded.sel.location.entries) {
            crate::publisher::persist_request_accounting(self.engine.app.bus.db(), &record);
        }
    }

    /// The conversation as the runner would send it, after request hooks. The output limit leaves room for
    /// `budget`, the most `deliver` sends; the request prepared here can be larger when the conversation overshot
    /// the threshold, and is only shrunk to fit after hooks have seen it.
    async fn prepare(&self, messages: &[Message], budget: i64) -> Result<Prepared, Fail> {
        let (mut req, names) = self.engine.request(self.loaded, false);
        let model = self.model;
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        req.model = model.language_model.clone();
        req.system = crate::prompt::system_request(
            crate::prompt::system_parts(
                self.loaded.sel.agent.system.as_deref(),
                &names,
                &crate::prompt::ModelIdentity::of(&model.model),
                &self.loaded.initial,
            ),
            &self.loaded.initial,
            &self.loaded.rendered,
        );
        let key = metadata_key(model);
        let mut lowered = crate::lower::to_request_messages(messages, &model.model_ref(), Some(&key));
        crate::prompt::unsupported_parts(&mut lowered, &model.capabilities().input, &model.model.provider_id);
        crate::prompt::bound_images(&mut lowered);
        req.messages = lowered;
        req.tool_choice = None;
        let max = crate::prompt::output_limit(
            model.output_limit().max(0) as u64,
            model.context_limit().max(0) as u64,
            Some((budget.max(0) as u64, 0)),
            0.0,
        );
        req.generation = Some(GenerationOptions { max_tokens: Some(max as f64), ..Default::default() });
        // `session.compaction` may shape the request or provide the summary (`result`).
        let (tools_before, messages_before, system_before) = (req.tools.len(), req.messages.len(), req.system.len());
        let shaped = crate::plugin_request::shape(
            &self.engine.app.plugins,
            &self.loaded.sel.location.key,
            crate::plugin_request::Kind::Compaction,
            &self.session_id,
            &self.loaded.sel.agent.id,
            &self.model.model_ref(),
            &mut req,
            None,
            self.loaded.sel.agent.system.as_deref(),
        )
        .await
        .map_err(|e| Fail::Failure(SessionError::new("unknown", e.to_string())))?;
        // A hook that supplied the result means no model call: nothing to account for.
        if shaped.result.is_none() {
            self.begin_accounting(&req, budget, &shaped, (tools_before, messages_before, system_before));
        }
        Ok(Prepared { request: req, http: shaped.http, result: shaped.result })
    }

    /// HO-37: the request side of this compaction run's record. Measurement only.
    fn begin_accounting(
        &self,
        request: &LLMRequest,
        budget: i64,
        shaped: &crate::plugin_request::Shaped,
        before: (usize, usize, usize),
    ) {
        use crate::publisher::{
            CompactionAccounting, HookAccounting, Measurement, PromptEstimate, RequestAccounting, RequestPurpose,
        };
        let (tools_before, messages_before, system_before) = before;
        let mut record = RequestAccounting::new(
            self.request_id.clone(),
            self.session_id.clone(),
            self.loaded.sel.session.parent_id.clone(),
            if self.background.is_some() { RequestPurpose::Precompute } else { RequestPurpose::Compaction },
            self.model.model.provider_id.clone(),
            self.model.model.id.clone(),
            self.model.model_ref().variant.clone(),
            rally_schema::id::now_ms(),
        );
        record.agent = Measurement::Reported(self.loaded.sel.agent.id.clone());
        record.estimate = PromptEstimate {
            // A single summed estimate, not an anchor plus a remainder.
            anchor_measured: Measurement::Missing,
            remainder_estimated: Measurement::Missing,
            prompt: Measurement::Estimated(estimate_llm_request(request)),
            measured_prompt: Measurement::Missing,
            output_limit: request
                .generation
                .as_ref()
                .and_then(|g| g.max_tokens)
                .map(|m| Measurement::Estimated(m.max(0.0) as u64))
                .unwrap_or(Measurement::Missing),
            context_limit: Measurement::Reported(self.model.context_limit().max(0) as u64),
            ceiling: if budget >= 0 { Measurement::Estimated(budget as u64) } else { Measurement::Missing },
        };
        record.compaction = CompactionAccounting {
            due_reason: Some(trigger_label(self.trigger).to_string()),
            precompute_trigger: self.background.is_some(),
        };
        record.hooks = HookAccounting {
            tools_before,
            tools_after: request.tools.len(),
            messages_before,
            messages_after: request.messages.len(),
            system_parts_before: system_before,
            system_parts_after: request.system.len(),
            tools_remapped: shaped.tools.is_some(),
            result_override: shaped.result.is_some(),
            http_hook: shaped.http.is_some(),
        };
        record.token_semantics = crate::publisher::token_semantics(&metadata_key(self.model));
        record.retry.attempt = 1;
        // The start row: a background summary can be aborted before it finishes (it is then
        // discarded), and a crash can end a foreground one. Leaving `started` behind makes that
        // visible instead of losing the request; the terminal write replaces it by request id.
        if rally_config::fold::request_accounting(&self.loaded.sel.location.entries) {
            let mut started = record.clone();
            started.status = crate::publisher::RequestStatus::Started;
            crate::publisher::persist_request_accounting(self.engine.app.bus.db(), &started);
        }
        *self.accounting.lock() = Some(record);
    }

    fn fit_output(&self, request: LLMRequest, size: Option<(u64, u64)>) -> LLMRequest {
        fit_output(request, self.model.output_limit().max(0) as u64, self.model.context_limit().max(0) as u64, size)
    }

    /// `measuredPrompt`: the prompt size, only while the model, variant and agent that were measured still match;
    /// they shape the request.
    fn measured_prompt(&self, messages: &[Message]) -> Option<(u64, u64)> {
        let model = self.model.model_ref();
        let Message::Assistant(anchor) = messages.iter().rev().find(|m| has_measured_prompt(m, &model))? else { return None };
        if anchor.model.id != model.id || anchor.model.variant != model.variant || anchor.agent != self.loaded.sel.agent.id {
            return None;
        }
        Some(estimate_prompt_view(&PromptView {
            messages,
            model,
            provider_metadata_key: metadata_key(self.model),
            input_modalities: &self.model.capabilities().input,
            // Unused: there is a measured response.
            system: &[],
            tools: &[],
            tail: &[],
            agent: Some(&self.loaded.sel.agent.id),
            anchor: AnchorPolicy::Request,
            estimator: TokenEstimator::LEGACY,
        }))
    }

    async fn stream(&self, request: LLMRequest, http: Option<Arc<dyn HttpHook>>) -> Result<Streamed, Fail> {
        let costs = costs(self.model);
        let mut streamed = Streamed { text: String::new() };
        let mut stream = self.engine.client.stream_with(request, self.cancel.clone(), http).await.map_err(Fail::Ai)?;
        while let Some(event) = stream.next().await {
            match event.map_err(Fail::Ai)? {
                LLMEvent::ProviderError { message, classification, .. } => {
                    let classification = match classification.as_deref() {
                        None => return Err(failure("provider.error", &message)),
                        Some("context-overflow") => Some(FailureClassification::ContextOverflow),
                        Some("payload-too-large") => Some(FailureClassification::PayloadTooLarge),
                        Some(_) => None,
                    };
                    return Err(Fail::Ai(AIError::new(ErrorKind::InvalidRequest { parameter: None, classification }, message)));
                }
                LLMEvent::TextDelta { text, .. } if self.background.is_some() => streamed.text.push_str(&text),
                LLMEvent::TextDelta { text, .. } => {
                    self.engine.app.bus.publish_session_ephemeral(
                        &self.session_id,
                        "session.compaction.delta",
                        json!({"sessionID": self.session_id, "text": text}),
                    );
                    streamed.text.push_str(&text);
                }
                LLMEvent::StepFinish { usage, .. } => {
                    let (cost, tokens) = crate::usage::record(usage.as_ref(), &costs);
                    self.spend(cost, tokens)?;
                }
                LLMEvent::Finish { reason, .. } => match reason.normalized {
                    FinishReason::Unknown => {
                        return Err(Fail::Ai(AIError::new(
                            ErrorKind::InvalidProviderOutput { classification: Some("incomplete-stream".into()), route: None },
                            "The provider response ended with an unknown finish reason.",
                        )));
                    }
                    FinishReason::Error => {
                        return Err(Fail::Ai(AIError::unknown_provider("Compaction generation failed")));
                    }
                    FinishReason::Length => {
                        return Err(failure("compaction.failed", "Compaction summary reached the output token limit"));
                    }
                    FinishReason::ContentFilter => {
                        return Err(Fail::Failure(crate::publisher::content_filter_error(
                            "Compaction summary was blocked by the provider",
                            reason.category.as_deref(),
                            reason.explanation.as_deref(),
                        )));
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        Ok(streamed)
    }

    async fn send(&self, mode: &Mode, prepared: &Prepared, request: LLMRequest, size: Option<(u64, u64)>) -> Result<Res, Fail> {
        match mode {
            Mode::Native => Err(failure(
                "provider.unsupported-operation",
                &format!("Native compaction is not supported for {}/{}", request.model.provider, request.model.route.id),
            )),
            Mode::Summary { prompt, checkpoint } => {
                // Hooks saw the request without the summary prompt, so it is appended here. A reply that ignores
                // the template gets one reminder before it counts as a failure (or, for a structured checkpoint,
                // before it is accepted as degraded).
                let mut prompted = request;
                prompted.messages.push(LlmMessage::user_text(prompt.clone()));
                let prompted = self.fit_output(prompted, size.map(|(m, e)| (m, e + token_estimate(prompt))));
                let reply = self.stream(prompted.clone(), prepared.http.clone()).await?;
                let accepted = match checkpoint {
                    None => filled(&reply.text),
                    Some(_) => checkpoint_has_heading(&reply.text),
                };
                if accepted {
                    return Ok(checkpoint_result(&reply.text, checkpoint.clone(), false));
                }
                let mut nudged = prompted;
                nudged.messages.push(LlmMessage::user_text(NUDGE));
                let nudged = self.fit_output(nudged, size.map(|(m, e)| (m, e + token_estimate(prompt) + token_estimate(NUDGE))));
                let retry = self.stream(nudged, prepared.http.clone()).await?;
                if checkpoint.is_some() && checkpoint_has_heading(&retry.text) {
                    // Partly filled after the reminder: keep it and flag it degraded rather than
                    // lose the whole checkpoint (HO-14/HO-16). A reply with no heading at all
                    // still fails, as the free-form one did.
                    return Ok(checkpoint_result(&retry.text, checkpoint.clone(), true));
                }
                if filled(&retry.text) {
                    return Ok(Res { text: retry.text, native: None, metadata: None });
                }
                Err(failure(
                    "compaction.failed",
                    if retry.text.trim().is_empty() {
                        "Compaction produced no summary"
                    } else {
                        "Compaction summary did not match the required template"
                    },
                ))
            }
        }
    }

    /// Sends the request as-is if it is estimated to fit `fit`, else `history` as-is if it fits `target`, and
    /// otherwise `history` as text aimed at `target` (see [`flatten_and_drop_oldest`]). Until the provider
    /// rejects something as too long, a request that cannot be made to fit is sent whole. A "too long" rejection
    /// means the estimate ran low, so the next attempts aim at 85%, 70%, 50%, then 35% of the first rejected
    /// request's estimate, each shortening the transcript again from scratch, and a rejection after those gives
    /// up. A "payload too large" rejection of an unchanged request resends it as text without counting; one on
    /// text counts as "too long". Other provider errors resend under the session's retry policy. `measured`, when
    /// given, sizes the unchanged request until the provider rejects it; after that it is only sent as text.
    /// `history_is_prepared`: `history` is the prepared request itself (no tail to leave out).
    #[allow(clippy::too_many_arguments)]
    async fn deliver(
        &self,
        prepared: &Prepared,
        mode: Mode,
        mut target: i64,
        fit: i64,
        history: &LLMRequest,
        measured_size: Option<(u64, u64)>,
        history_is_prepared: bool,
        text: bool,
        messages: &[Message],
    ) -> Result<Res, Fail> {
        if let Some(text) = &prepared.result {
            return Ok(Res { text: text.clone(), native: None, metadata: None });
        }
        let model_ref = self.model.model_ref();
        let mut policy = crate::retry::Policy::default();
        let mut rejections = 0usize;
        let mut rejected: Option<u64> = None;
        let mut as_text = text;
        let mut fit = fit;
        loop {
            let measured = if rejections == 0 { measured_size } else { None };
            // `(request, unchanged, is the prepared request)`
            let unchanged = if as_text {
                None
            } else if measured.map(|(m, e)| m + e).unwrap_or_else(|| estimate_llm_request(&prepared.request)) as i64 <= fit {
                Some((prepared.request.clone(), true))
            } else if estimate_llm_request(history) as i64 <= target {
                Some((history.clone(), history_is_prepared))
            } else {
                None
            };
            let (request, unchanged, is_prepared) = match unchanged {
                Some((r, p)) => (Some(r), true, p),
                None => match flatten_and_drop_oldest(history, messages, &model_ref, Some(target)) {
                    Some(r) => (Some(r), false, false),
                    None if rejections > 0 => (None, false, false),
                    None if as_text => (flatten_and_drop_oldest(history, messages, &model_ref, None), false, false),
                    None => (Some(history.clone()), true, history_is_prepared),
                },
            };
            let Some(request) = request else {
                return Err(failure(
                    "compaction.failed",
                    "The compaction request cannot be reduced further without losing the latest exchange or checkpoint",
                ));
            };
            let estimate = estimate_llm_request(&request);
            let size = if is_prepared { measured } else { None };
            let cause = match self.send(&mode, prepared, request, size).await {
                Ok(r) => return Ok(r),
                Err(Fail::Ai(cause)) => cause,
                Err(other) => return Err(other),
            };
            let error = crate::errors::from_ai(&cause);
            let too_large = cause.classification() == Some(FailureClassification::PayloadTooLarge);
            if too_large && unchanged {
                as_text = true;
                continue;
            }
            if too_large || cause.is_context_overflow() {
                let Some(step) = SHRINK_STEPS.get(rejections) else { return Err(Fail::Failure(error)) };
                let first = *rejected.get_or_insert(size.map(|(m, e)| m + e).unwrap_or(estimate));
                // The characters can still say the rejected request fits, so it only goes out again as text.
                if size.is_some() {
                    as_text = true;
                }
                target = (first as f64 * step).floor() as i64;
                fit = target;
                rejections += 1;
                continue;
            }
            let Some(decision) = policy.decide(&cause, cause.is_retryable()) else { return Err(Fail::Failure(error)) };
            tokio::time::sleep(Duration::from_millis(decision.delay)).await;
        }
    }

    /// ```text
    ///   first:  [E1 … E8][E9 E10]                  →  [S1 + "E9 E10"]
    ///   again:  [S1 + "E9 E10"][E11 … E18][E19]    →  [S2 + "E19"]      S2 covers the whole current conversation
    /// ```
    ///
    /// The model is sent the whole conversation, including the tail kept beside the summary, then the summary
    /// prompt, so the summary reuses the normal request's prompt cache.
    async fn summarize(&self, budget: i64, settings: &Settings) -> Result<Res, Fail> {
        let messages = self.messages();
        let Some(split) = split_conversation(messages, settings.keep) else {
            return Err(failure("compaction.unavailable", "Nothing to compact yet"));
        };
        // A background summary covers all of its messages; what follows them is kept when it is swapped in.
        let keep_id = if self.background.is_some() { None } else { split.keep_id };
        let previous = previous_compaction(messages).and_then(previous_summary);
        // `compaction.checkpoint_schema`: the structured schema by default, the legacy free-form
        // template when it is turned off (HO-14).
        let structured = settings.checkpoint_schema;
        let legacy = previous.is_some_and(|s| s.contains(LEGACY_HEADING));
        let prompt = if structured {
            build_checkpoint_prompt(previous.is_some(), legacy)
        } else {
            build_prompt(previous.is_some(), legacy)
        };
        // HO-13: the summary request sees a deterministic pruned view of old tool results. The
        // stored messages are untouched, and the same view feeds the flatten path in `deliver`.
        let (pruned, pruned_cuts) = if settings.prune_tool_results {
            prune_tool_results(messages)
        } else {
            (messages.to_vec(), Vec::new())
        };
        let prepared = self.prepare(&pruned, budget).await?;
        // Size the unchanged request with the number that decided to compact: the last response's count plus an
        // estimate of what came after it. Characters overstate a conversation whose old reasoning the provider drops.
        // A hook can still make this request larger than that count; the provider then rejects it and it is resent as
        // text. An overflow already proved the count low, so it keeps the character estimate.
        let measured = if *self.trigger == Trigger::Overflow { None } else { self.measured_prompt(&pruned) };
        let overhead = (token_estimate(&prompt) + token_estimate(NUDGE)) as i64;
        // Automatic compaction starts past the ceiling, so the whole conversation is sent unchanged while the window
        // can still fit the summary. Below that, the history before the tail is sent instead: unchanged when it
        // fits, and as text otherwise.
        let limit = self.model.limit();
        let output = prepared.request.generation.as_ref().and_then(|g| g.max_tokens);
        let fit = if *self.trigger == Trigger::Overflow { budget } else { budget.max(summary_room(limit.context, limit.input, output)) };
        let history = without_tail(&prepared.request, keep_id.as_deref());
        let history_is_prepared = !keep_id.as_deref().is_some_and(|k| prepared.request.messages.iter().any(|m| m.id.as_deref() == Some(k)));
        // The provider just rejected this conversation, so sending it unchanged again would be rejected too.
        let overflow = *self.trigger == Trigger::Overflow;
        // HO-14/HO-16: the user's own words, appended to the checkpoint after the model's
        // sections, and everything the model-visible checkpoint had to leave out.
        let checkpoint = structured.then(|| {
            let upto = keep_id.as_deref().and_then(|k| messages.iter().position(|m| m.id() == k)).unwrap_or(messages.len());
            let (verbatim, omitted) = verbatim_user_block_with_omitted(previous, messages, upto, CHECKPOINT_USER_BUDGET);
            let mut degraded = Vec::new();
            if omitted > 0 {
                degraded.push(format!("{omitted} older user messages omitted from the verbatim section"));
            }
            if !pruned_cuts.is_empty() {
                degraded.push(format!("{} old tool results pruned from the summary request", pruned_cuts.len()));
            }
            CheckpointPlan { verbatim, degraded }
        });
        // Boxed (here and on the native path): the request attempts, each opening a stream, are a large future.
        let delivered = self.deliver(
            &prepared,
            Mode::Summary { prompt, checkpoint },
            budget - overhead,
            fit - overhead,
            &history,
            measured,
            history_is_prepared,
            overflow,
            &pruned,
        );
        let mut result = Box::pin(delivered).await?;
        let Some(keep_id) = keep_id else { return Ok(result) };
        // A compaction hook may choose its own kept range.
        let mut metadata = Metadata::new();
        metadata.insert("keepID".into(), Value::String(keep_id));
        metadata.extend(result.metadata.take().unwrap_or_default());
        result.metadata = Some(metadata);
        Ok(result)
    }

    async fn compact_natively(&self, budget: i64) -> Result<Res, Fail> {
        let messages = &self.loaded.messages;
        if !messages.iter().any(|m| !message_to_text(m).is_empty()) {
            return Err(failure("compaction.unavailable", "Nothing to compact yet"));
        }
        let prepared = self.prepare(messages, budget).await?;
        let history = prepared.request.clone();
        Box::pin(self.deliver(&prepared, Mode::Native, budget, budget, &history, None, true, false, messages)).await
    }

    /// The shadowed range of this checkpoint, for the compaction row's metadata: from the first
    /// message the summary replaces to the kept tail (or the end), with the model-visible token
    /// count and the summarizer. Read-only: nothing is removed from rally.db.
    fn shadowed_metadata(&self, keep: Option<&str>) -> anyhow::Result<Value> {
        let db = self.engine.app.bus.db();
        let session = self.session_id.as_str();
        let seq_of = |id: &str| -> anyhow::Result<Option<i64>> {
            Ok(db.with(|c| {
                let mut statement = c.prepare("SELECT seq FROM session_message WHERE session_id = ? AND id = ?")?;
                let mut rows = statement.query([session, id])?;
                match rows.next()? {
                    Some(row) => Ok(Some(row.get(0)?)),
                    None => Ok(None),
                }
            })?)
        };
        let messages = self.messages();
        let keep_index = keep.and_then(|keep| messages.iter().position(|m| m.id() == keep));
        let start = match messages.first() {
            Some(m) => seq_of(m.id())?.unwrap_or(0),
            None => 0,
        };
        let end = match keep_index {
            Some(i) => seq_of(messages[i].id())?.unwrap_or(start),
            None => match messages.last() {
                Some(m) => seq_of(m.id())?.map(|seq| seq + 1).unwrap_or(start),
                None => start,
            },
        };
        let window = &messages[..keep_index.unwrap_or(messages.len())];
        let model = self.model.model_ref();
        let lowered = crate::lower::to_llm_messages(window, &model, None);
        let token_count: u64 = lowered.iter().map(estimate_message).sum();
        Ok(json!({
            "startSeq": start,
            "endSeq": end,
            "tokenCount": token_count,
            "messages": lowered.len(),
            "provider": model.provider_id,
            "model": model.id,
            "variant": model.variant,
        }))
    }

    fn publish(&self, outcome: Result<Res, SessionError>) -> anyhow::Result<CompactOutcome> {
        let (cost, tokens) = match self.spent.lock().clone() {
            Some((c, t)) => (Some(c), Some(t)),
            None => (None, None),
        };
        match outcome {
            Err(error) => {
                self.engine.app.bus.commit_one(SessionEvent::CompactionFailed {
                    session_id: self.session_id.clone(),
                    reason: self.trigger.reason(),
                    error: error.clone(),
                    input_id: self.trigger.input_id(),
                    cost,
                    tokens,
                })?;
                Ok(CompactOutcome::Failed(error))
            }
            Ok(res) => {
                // HO-15: name the range this checkpoint shadows, so what the model no longer sees
                // is recorded on the row (the original messages stay in rally.db).
                let mut metadata = res.metadata.unwrap_or_default();
                let keep = metadata.get("keepID").and_then(Value::as_str).map(str::to_string);
                match self.shadowed_metadata(keep.as_deref()) {
                    Ok(shadowed) => {
                        // HO-17: the structured handoff is derived from the same checkpoint and
                        // stored beside the shadowed range. rally.db stays authoritative; the
                        // original messages are untouched. `handoff.enabled` gates both sides.
                        if rally_config::fold::handoff_enabled(&self.loaded.sel.location.entries) {
                            let handoff = crate::history::Handoff::from_checkpoint(&res.text, &shadowed);
                            if !handoff.is_empty() {
                                match serde_json::to_value(&handoff) {
                                    Ok(value) => {
                                        metadata.insert("handoff".into(), value);
                                    }
                                    Err(error) => tracing::warn!(%error, "could not record the handoff"),
                                }
                            }
                        }
                        metadata.insert("shadowed".into(), shadowed);
                    }
                    Err(error) => tracing::warn!(%error, "could not record the shadowed range"),
                }
                self.engine.app.bus.commit(vec![Durable1 {
                    event: SessionEvent::CompactionEnded {
                        session_id: self.session_id.clone(),
                        reason: self.trigger.reason(),
                        model: Some(self.model.model_ref()),
                        native: res.native,
                        text: res.text,
                        cost,
                        tokens,
                    },
                    metadata: Some(metadata),
                    id: None,
                }])?;
                Ok(CompactOutcome::Completed)
            }
        }
    }
}

impl Engine {
    /// HO-01: the estimator for this context. The legacy UTF-16/4 estimate unless
    /// `context.estimator` is `calibrated`; then script-aware, media-sized and corrected by the
    /// stored ratio for this provider/model.
    pub fn estimator(&self, loaded: &Loaded) -> TokenEstimator {
        if !calibration_enabled(&loaded.sel.location.entries) {
            return TokenEstimator::LEGACY;
        }
        let model = &loaded.resolved;
        let cap = model.limit().input.unwrap_or(0).max(0) as u64;
        let correction = load_calibration(self.app.bus.db(), &model.model.provider_id, &model.model.id)
            .map(|c| c.ratio)
            .unwrap_or(1_000);
        TokenEstimator::calibrated(correction, cap)
    }

    /// `estimatePrompt(context)` for the request this step would send: the same estimate
    /// `request_with_size` sizes the output limit with, under the context-size anchor policy.
    pub fn estimate_prompt(&self, loaded: &Loaded) -> (u64, u64) {
        let (_, _, size) = self.request_with_size_for(loaded, false, AnchorPolicy::Context);
        (size.anchor_measured, size.remainder_estimated)
    }

    /// `estimateContext = measured + estimated`
    pub fn estimate_context(&self, loaded: &Loaded) -> u64 {
        let (m, e) = self.estimate_prompt(loaded);
        m + e
    }

    /// `due(context, ceiling)`: false right after a completed compaction, or while the latest measured
    /// response predates the latest native checkpoint; else whether the context estimate reaches the ceiling.
    pub fn compaction_due(&self, loaded: &Loaded, ceiling: Option<i64>) -> bool {
        self.compaction_due_with(loaded, ceiling, None)
    }

    /// [`Engine::compaction_due`] with the context's estimate when it is already known.
    pub fn compaction_due_with(&self, loaded: &Loaded, ceiling: Option<i64>, estimate: Option<(u64, u64)>) -> bool {
        let messages = &loaded.messages;
        if messages.last().is_some_and(is_completed_compaction) {
            return false;
        }
        let model = loaded.resolved.model_ref();
        let measured = messages.iter().rposition(|m| has_measured_prompt(m, &model)).map(|i| i as i64).unwrap_or(-1);
        let checkpoint = messages.iter().rposition(is_native_compaction).map(|i| i as i64).unwrap_or(-1);
        if measured < checkpoint {
            return false;
        }
        match ceiling {
            None => false,
            Some(c) => estimate.map(|(m, e)| m + e).unwrap_or_else(|| self.estimate_context(loaded)) as i64 >= c,
        }
    }

    async fn compaction_model(&self, loaded: &Loaded) -> Option<ResolvedModel> {
        let agent = loaded.sel.agents.items.get("compaction")?;
        // HO-34: the summary model follows the documented utility precedence (explicit agent
        // model, `models.utility.compaction`, the session model, the catalog default), validated
        // against this turn's catalog. With no agent model and no profile this keeps today's
        // path (the session model); an unfit named model is refused, never silently downgraded.
        let profile = crate::ladder::utility_profile(&loaded.sel.location.entries);
        if agent.model.is_none() && profile.is_empty() {
            return None;
        }
        // Same catalog the turn itself resolved against: a compaction resolves inside the turn, so a
        // provider the driver carried must be there too, or the summary would run on another model.
        let catalog = self
            .models
            .catalog_for_session(&loaded.sel.location.entries, Some(&loaded.sel.location.key), &loaded.sel.session.id)
            .await
            .ok()?;
        let explicit = agent.model.as_ref().map(crate::ladder::model_key);
        let session = crate::ladder::model_key(&loaded.resolved.model_ref());
        let default = catalog.default_model().map(|m| m.key());
        let resolution = match crate::ladder::resolve_utility(
            crate::ladder::UtilityRole::Compaction,
            explicit.as_deref(),
            &profile,
            Some(session.as_str()),
            default.as_deref(),
            catalog.models(),
            // A summary model smaller than the main window is supported: the summarized range
            // shrinks to fit it (HO-18), so the context-fit check is deliberately not applied.
            None,
        ) {
            Ok(resolution) => resolution,
            Err(error) => {
                tracing::warn!(%error, "compaction summary model is unfit; using the session model");
                return None;
            }
        };
        crate::ladder::log_utility(&resolution);
        let target = crate::ladder::model_ref(&resolution.model)?;
        self.models
            .resolve_selected(Some(&loaded.sel.location.key), &catalog, &loaded.sel.session.id, &target, crate::plugin_request::Kind::Compaction, &agent.id)
            .await
            .ok()
    }

    /// `SessionCompaction.compact(trigger)`: one span, the parent of every request the compaction sends (the summary,
    /// its reminder, the shorter resends).
    pub async fn compact(self: &Arc<Self>, loaded: &Loaded, trigger: Trigger, cancel: CancellationToken) -> anyhow::Result<CompactOutcome> {
        self.compact_with_estimate(loaded, trigger, cancel, None).await
    }

    /// [`Self::compact`] with the step's already-computed estimate, so the due check does not
    /// estimate the prompt a second time (HO-03).
    pub async fn compact_with_estimate(
        self: &Arc<Self>,
        loaded: &Loaded,
        trigger: Trigger,
        cancel: CancellationToken,
        estimate: Option<(u64, u64)>,
    ) -> anyhow::Result<CompactOutcome> {
        // Boxed: the summary request's future is large, and the turn's step awaits a compaction before every call.
        rally_util::trace::span(Box::pin(self.compact_in_span(loaded, trigger, cancel, estimate))).await
    }

    async fn compact_in_span(
        self: &Arc<Self>,
        loaded: &Loaded,
        trigger: Trigger,
        cancel: CancellationToken,
        estimate: Option<(u64, u64)>,
    ) -> anyhow::Result<CompactOutcome> {
        let settings = Settings::from_entries(&loaded.sel.location.entries);
        let session_model = &loaded.resolved;
        // Only the user compacts when automatic compaction is off, overflow included.
        if !matches!(trigger, Trigger::Manual { .. }) && !settings.auto {
            return Ok(CompactOutcome::Skipped);
        }
        if trigger == Trigger::Auto {
            let limit = session_model.limit();
            if !self.compaction_due_with(loaded, calculate_ceiling(limit.context, limit.input, settings.buffer.as_ref()), estimate) {
                return Ok(CompactOutcome::Skipped);
            }
        }
        let held = self.precomputed.lock().remove(&loaded.sel.session.id);
        let native = session_model.compaction.as_deref() == Some("native");
        let agent_model = if native { None } else { self.compaction_model(loaded).await };
        let model = agent_model.as_ref().unwrap_or(session_model);
        let limit = model.limit();
        // An unknown window never triggers auto compaction, but the compaction request still needs a size to aim for.
        let cap = calculate_ceiling(limit.context, limit.input, settings.buffer.as_ref())
            .or_else(|| calculate_ceiling(UNKNOWN_WINDOW, limit.input, settings.buffer.as_ref()))
            .unwrap_or(i64::MAX);
        // The provider just rejected this context, so the estimate ran low; the first attempt already aims below it.
        let budget = if trigger == Trigger::Overflow {
            cap.min((self.estimate_context(loaded) as f64 * SHRINK_STEPS[0]).floor() as i64)
        } else {
            cap
        };

        // HO-15: one compaction at a time per session. The lock is taken before the running row
        // exists, so a refused lock leaves nothing behind; a lock left by a dead process is
        // reported and replaced, never a wedge.
        let (lock, orphaned) = CompactionLock::acquire(self.app.bus.db(), &loaded.sel.session.id, trigger_label(&trigger))?;
        if let Some(previous) = orphaned {
            tracing::warn!(
                trigger = %previous.trigger,
                started = previous.started,
                pid = previous.pid,
                "replacing an interrupted compaction's lock"
            );
        }
        let _lock = lock;

        let run = Run {
            engine: self,
            loaded,
            model,
            trigger: &trigger,
            session_id: loaded.sel.session.id.clone(),
            cancel: cancel.clone(),
            spent: Mutex::new(None),
            background: None,
            request_id: format!(
                "compaction:{}:{}:{}",
                loaded.sel.session.id,
                trigger_label(&trigger),
                rally_schema::id::now_ms()
            ),
            accounting: Mutex::new(None),
            reused: Mutex::new(None),
            sends: Mutex::new(0),
        };
        // The runner opened the manual compaction's message when it delivered the `/compact` item. An automatic
        // one opens here, before any wait.
        if !matches!(trigger, Trigger::Manual { .. }) {
            self.app.bus.commit_one(SessionEvent::CompactionStarted {
                session_id: run.session_id.clone(),
                reason: CompactionReason::Auto,
                input_id: None,
            })?;
        }
        let work = async {
            // A summary still being written shows as a running compaction while it is waited for.
            if let Some(held) = held
                && let Some(res) = use_precomputed(&run, held, budget, native).await
            {
                return Ok(res);
            }
            if native { run.compact_natively(budget).await } else { run.summarize(budget, &settings).await }
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            r = work => Some(r),
        };
        let Some(result) = result else {
            run.finish_accounting(crate::publisher::RequestStatus::Cancelled);
            // A manual compaction settles through its `/compact` inbox item, which the runner owns.
            if !matches!(trigger, Trigger::Manual { .. }) {
                run.publish(Err(SessionError::new("compaction.interrupted", "Compaction was interrupted")))?;
            }
            return Err(Interrupted.into());
        };
        run.finish_accounting(match &result {
            Ok(_) => crate::publisher::RequestStatus::Completed,
            Err(_) => crate::publisher::RequestStatus::Failed,
        });
        match result {
            Ok(res) => run.publish(Ok(res)),
            Err(Fail::Failure(error)) => run.publish(Err(error)),
            Err(Fail::Ai(cause)) => run.publish(Err(crate::errors::from_ai(&cause))),
            Err(Fail::Defect(e)) => Err(e),
        }
    }
}

/// `usePrecomputed`: the held summary plus everything since it, kept verbatim, when it still describes this
/// conversation and that tail is short. Waits for a summary still being written. `None`, after stopping the
/// background work, when it cannot be used; compaction then summarizes as usual. A summary is plain text, so it
/// serves any model (and an overflow compaction too), but a session that switched to native compaction compacts
/// natively.
async fn use_precomputed(run: &Run<'_>, held: Precomputed, budget: i64, native: bool) -> Option<Res> {
    let messages = &run.loaded.messages;
    let index = held_index(&held, messages);
    let usable = !native && index.is_some_and(|i| tail_tokens(messages, i) <= tail_limit(budget));
    let Precomputed { keep_id, usage, task, shrink, .. } = held;
    let mut task = AbortOnDrop(task);
    if !usable {
        return None;
    }
    let mut res = match (&mut task.0).await {
        Ok(Ok(res)) => res,
        _ => return None,
    };
    // Background calls were billed as they finished; the compaction's message still shows what it cost.
    for (cost, tokens) in usage.lock().iter() {
        run.add_spent(*cost, tokens);
        // The background request wrote its own accounting record; remember this share so the
        // compaction's record does not count it again.
        let mut reused = run.reused.lock();
        match reused.as_mut() {
            Some((c, t)) => {
                *c += *cost;
                t.add(tokens);
            }
            None => *reused = Some((*cost, tokens.clone())),
        }
    }
    let mut metadata = Metadata::new();
    metadata.insert("keepID".into(), Value::String(keep_id));
    if let Some(reason) = shrink {
        metadata.insert("summaryWindowShrunk".into(), Value::String(reason));
    }
    metadata.extend(res.metadata.take().unwrap_or_default());
    res.metadata = Some(metadata);
    Some(res)
}

/// HO-18: whether a background summary is worth starting.
///
/// A held summary is only useful if another request follows. Mid-turn it will; at idle it will
/// only if input is already queued. Otherwise the summary is billed and then likely discarded.
fn precompute_worthwhile(mid_turn: bool, pending_input: bool) -> Result<(), &'static str> {
    if mid_turn || pending_input {
        Ok(())
    } else {
        Err("the session is going idle with no queued input: a held summary would likely be discarded after being billed")
    }
}

/// HO-18: how far to summarize when the summary model's window is smaller than the main model's.
///
/// Returns the message index to keep (never past `anchor`) and a reason when the range was
/// shrunk, or `None` when not even one measured response fits the summary model. The reason is
/// what `use_precomputed` records on the compaction it delivers.
fn summary_anchor(messages: &[Message], anchor: usize, cap: i64, main_window: i64, summary_window: i64) -> Option<(usize, Option<String>)> {
    if summary_window <= 0 || main_window <= 0 || summary_window >= main_window {
        return Some((anchor, None));
    }
    // The summary request carries the main request's system prompt and tools, and needs room
    // for its own reply: keep a quarter of the summary model's ceiling for them.
    let text_budget = (cap.max(0) as u64) * 3 / 4;
    let text_tokens = |index: usize| {
        let text: Vec<String> = messages[..index].iter().map(message_to_text).filter(|t| !t.is_empty()).collect();
        token_estimate(&text.join("\n\n"))
    };
    let is_boundary = |index: usize| matches!(&messages[index], Message::Assistant(a) if a.tokens.is_some());
    if is_boundary(anchor) && text_tokens(anchor) <= text_budget {
        return Some((anchor, None));
    }
    for candidate in (1..anchor).rev() {
        if !is_boundary(candidate) {
            continue;
        }
        if text_tokens(candidate) <= text_budget {
            return Some((
                candidate,
                Some(format!(
                    "summary model window {summary_window} < main model window {main_window}; summarized range shrunk to {candidate} of {anchor} messages (text budget {text_budget})"
                )),
            ));
        }
    }
    None
}

impl Engine {
    /// `precompute`: once the context is within `PRECOMPUTE_LEAD` of the ceiling (at most half the room the cycle
    /// started with), and the latest response's prompt cache still has `CACHE_MARGIN` to live, summarizes everything
    /// before that response in the background. That is the prefix the provider just processed, so the summary request
    /// reads it from the prompt cache. The summary is held, not applied: swapping it in now would rewrite the prefix
    /// and throw away the cache for every step until compaction is actually due. One summary is held per session
    /// until compaction takes it, or until it fails or falls too far behind, when a newer response replaces it.
    /// `fresh`: load the session's latest history into the context first (the step before going idle).
    pub async fn precompute(self: &Arc<Self>, loaded: &Loaded, fresh: bool) -> anyhow::Result<bool> {
        self.precompute_with_estimate(loaded, fresh, None).await
    }

    /// [`Self::precompute`] with the step's already-computed estimate, so the precompute trigger does
    /// not estimate the prompt a second time (HO-03). A `fresh` call ignores it: the history is
    /// reloaded first, so the estimate no longer describes the context.
    pub async fn precompute_with_estimate(
        self: &Arc<Self>,
        loaded: &Loaded,
        fresh: bool,
        estimate: Option<(u64, u64)>,
    ) -> anyhow::Result<bool> {
        let estimate = if fresh { None } else { estimate };
        let settings = Settings::from_entries(&loaded.sel.location.entries);
        if !settings.background || !settings.auto {
            return Ok(false);
        }
        if settings.precompute == PrecomputeMode::Guarded {
            let pending_input = crate::inbox::has(&self.app.bus, &loaded.sel.session.id, None).unwrap_or(false);
            if let Err(reason) = precompute_worthwhile(!fresh, pending_input) {
                tracing::debug!(session = %loaded.sel.session.id, reason, "precompute skipped");
                return Ok(false);
            }
        }
        let reloaded;
        let loaded = if fresh {
            let messages = crate::history::load(&self.app.db, &loaded.sel.session.id, crate::history::Boundary::Latest)?;
            reloaded = Loaded { messages, ..loaded.clone() };
            &reloaded
        } else {
            loaded
        };
        if loaded.resolved.compaction.as_deref() == Some("native") {
            return Ok(false);
        }
        let limit = loaded.resolved.limit();
        // An unknown window has an infinite ceiling, which this never reaches. Past the ceiling it still starts: at
        // the end of a turn, the next prompt then swaps it in instead of waiting for a summary.
        let Some(ceiling) = calculate_ceiling(limit.context, limit.input, settings.buffer.as_ref()) else { return Ok(false) };
        let estimate = estimate.unwrap_or_else(|| self.estimate_prompt(loaded));
        let model_ref = loaded.resolved.model_ref();
        let messages = &loaded.messages;
        // On a small window the lead is at most half the room the cycle started with, so the summary still covers
        // more than the previous one.
        let cycle_start = match messages.iter().find(|m| has_measured_prompt(m, &model_ref)) {
            Some(Message::Assistant(first)) => first.tokens.as_ref().map(prompt_tokens).unwrap_or(0),
            _ => 0,
        };
        let lead = PRECOMPUTE_LEAD.min((ceiling as f64 - cycle_start as f64) / 2.0);
        if ((estimate.0 + estimate.1) as f64) < ceiling as f64 - lead {
            return Ok(false);
        }
        let Some(anchor_index) = messages.iter().rposition(|m| has_measured_prompt(m, &model_ref)).filter(|i| *i > 0) else {
            return Ok(false);
        };
        let Message::Assistant(anchor) = &messages[anchor_index] else { return Ok(false) };
        if anchor.tokens.is_none() {
            return Ok(false);
        }
        let session_id = loaded.sel.session.id.clone();
        // HO-18: the summary runs on the compaction model when one is configured, and its
        // window may be smaller than the main model's.
        let model = self.compaction_model(loaded).await.unwrap_or_else(|| loaded.resolved.clone());
        let model_limit = model.limit();
        let cap = calculate_ceiling(model_limit.context, model_limit.input, settings.buffer.as_ref())
            .or_else(|| calculate_ceiling(UNKNOWN_WINDOW, model_limit.input, settings.buffer.as_ref()))
            .unwrap_or(i64::MAX);
        let Some((summary_index, shrink_reason)) = summary_anchor(
            messages,
            anchor_index,
            cap,
            loaded.resolved.limit().context,
            model_limit.context,
        ) else {
            tracing::debug!(session = %session_id, "precompute skipped: the summary model cannot hold the summarized prefix");
            return Ok(false);
        };
        let summary_id = messages[summary_index].id().to_string();
        if let Some(reason) = &shrink_reason {
            tracing::debug!(session = %session_id, reason, "precompute summarized range shrunk");
        }
        let existing = self.precomputed.lock().remove(&session_id);
        let failed = existing.as_ref().is_some_and(|e| e.state.load(Ordering::SeqCst) == 2);
        let failures = existing.as_ref().map(|e| e.failures).unwrap_or(0) + failed as u32;
        if let Some(existing) = existing {
            let index = held_index(&existing, messages);
            let keep = match index {
                Some(i) if !failed && tail_tokens(messages, i) <= existing.tail_limit => true,
                // Summarizing up to the same response again would repeat the same request.
                Some(_) => existing.keep_id == summary_id || failures >= PRECOMPUTE_MAX_FAILURES,
                None => false,
            };
            if keep {
                self.precomputed.lock().insert(session_id, existing);
                return Ok(false);
            }
            existing.cancel();
        }
        // After a model switch nothing is cached for the new model yet; wait until its first response has written it.
        if anchor.model.id != model_ref.id || anchor.model.variant != model_ref.variant {
            return Ok(false);
        }
        // The same once the latest response is older than the cache lifetime, as when the user comes back from a
        // break: the summary would write the whole prefix again, at the same time as the next request.
        let age = rally_schema::id::now_ms() as i64 - anchor.time.created as i64;
        if age > cache_lifetime(loaded.resolved.cache_ttl()) - CACHE_MARGIN {
            return Ok(false);
        }
        let usage = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::new(AtomicU8::new(0));
        let background = Background { messages: messages[..summary_index].to_vec(), usage: usage.clone() };
        // Owned before the spawn: `anchor` borrows `loaded`, which may borrow `reloaded`.
        let anchor_id = summary_id;
        let (engine, context, settings, done) = (self.clone(), loaded.clone(), settings.clone(), state.clone());
        // Forked inside the `SessionCompaction.precompute` span: the drain's trace, and that span is the parent of the
        // summary's requests.
        let task = tokio::spawn(rally_util::trace::inherit(rally_util::trace::span(async move {
            let trigger = Trigger::Auto;
            let run = Run {
                engine: &engine,
                loaded: &context,
                model: &model,
                trigger: &trigger,
                session_id: context.sel.session.id.clone(),
                cancel: CancellationToken::new(),
                spent: Mutex::new(None),
                background: Some(background),
                request_id: format!("precompute:{}:{}", context.sel.session.id, anchor_id),
                accounting: Mutex::new(None),
                reused: Mutex::new(None),
                sends: Mutex::new(0),
            };
            let result = run.summarize(cap, &settings).await;
            run.finish_accounting(if result.is_ok() {
                crate::publisher::RequestStatus::Completed
            } else {
                crate::publisher::RequestStatus::Failed
            });
            if let Err(Fail::Defect(error)) = &result {
                tracing::warn!(%error, "background compaction failed");
            }
            done.store(if result.is_ok() { 1 } else { 2 }, Ordering::SeqCst);
            result
        })));
        self.precomputed.lock().insert(
            session_id,
            Precomputed {
                first_id: messages.first().map(|m| m.id().to_string()),
                keep_id: anchor.id.clone(),
                tail_limit: tail_limit(cap),
                failures,
                usage,
                state,
                task,
                shrink: shrink_reason,
            },
        );
        Ok(true)
    }

    /// HO-18: the boundary and shrink reason of the summary held for `session_id` (for tests).
    #[doc(hidden)]
    pub fn precomputed_range(&self, session_id: &str) -> Option<(String, Option<String>)> {
        self.precomputed.lock().get(session_id).map(|held| (held.keep_id.clone(), held.shrink.clone()))
    }

    /// Whether a background summary held for `session_id` is still being written (for tests that need it settled).
    #[doc(hidden)]
    pub fn precompute_running(&self, session_id: &str) -> bool {
        self.precomputed.lock().get(session_id).is_some_and(|held| held.state.load(Ordering::SeqCst) == 0)
    }

    /// Stops the background summaries of the sessions `matches` selects (their location closed).
    pub fn cancel_precomputed(&self, matches: impl Fn(&str) -> bool) {
        self.precomputed.lock().retain(|session, held| {
            if matches(session) {
                held.cancel();
                false
            } else {
                true
            }
        });
    }
}

/// `recentUserMessages`: the newest whole, real user messages within `keep` tokens (no skills, no synthetic
/// guidance), lowered for the model. Used by native trigger-mechanism compaction.
pub fn recent_user_messages(messages: &[Message], model: &ModelRef, input_modalities: &[String], keep: u64) -> Vec<LlmMessage> {
    let users: Vec<Message> = messages
        .iter()
        .filter_map(|m| match m {
            Message::User { .. } => {
                let mut m = m.clone();
                if let Message::User { skills, .. } = &mut m {
                    *skills = None;
                }
                Some(m)
            }
            _ => None,
        })
        .collect();
    let mut sendable = crate::lower::to_llm_messages(&users, model, None);
    crate::prompt::unsupported_parts(&mut sendable, input_modalities, "");
    crate::prompt::bound_images(&mut sendable);
    let start = oldest_to_drop(&sendable, estimate_message, keep as i64);
    sendable.split_off(start)
}

#[cfg(test)]
mod estimator_switch_tests {
    use super::*;
    use rally_config::decode::Decode;

    fn entry(value: serde_json::Value) -> rally_config::schema::Entry {
        rally_config::schema::Entry::Document {
            path: None,
            info: rally_config::schema::Info::decode(&value).unwrap(),
            integration: None,
            wellknown: None,
        }
    }

    #[test]
    fn the_estimator_switch_reads_context_estimator() {
        assert!(!calibration_enabled(&[]), "legacy is the default");
        assert!(!calibration_enabled(&[entry(serde_json::json!({"context": {"estimator": "legacy"}}))]));
        assert!(calibration_enabled(&[entry(serde_json::json!({"context": {"estimator": "calibrated"}}))]));
    }
}

#[cfg(test)]
mod precompute_guard_tests {
    use super::*;

    /// HO-18: a background summary is only worth starting when something will follow it.
    #[test]
    fn precompute_waits_for_work_that_will_use_it() {
        assert!(precompute_worthwhile(true, false).is_ok(), "mid-turn the session continues");
        assert!(precompute_worthwhile(false, true).is_ok(), "queued input means another request");
        let err = precompute_worthwhile(false, false).unwrap_err();
        assert!(err.contains("discarded"), "{err}");
    }

    fn user(text: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "type": "user", "id": rally_schema::id::message(), "time": {"created": 0}, "text": text
        }))
        .unwrap()
    }

    fn measured(text: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "type": "assistant", "id": rally_schema::id::message(), "agent": "build",
            "model": {"id": "m1", "providerID": "mock"},
            "content": [{"type": "text", "text": text}],
            "tokens": {"input": 10, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}},
            "time": {"created": 0, "completed": 1}
        }))
        .unwrap()
    }

    /// HO-18: a summary model that cannot hold the main model's window summarizes less, and says why.
    #[test]
    fn a_small_summary_model_shrinks_the_range_with_a_reason() {
        let messages = vec![
            user("q1"),
            measured(&"a".repeat(4_000)),
            user("q2"),
            measured(&"b".repeat(4_000)),
            user("q3"),
            measured(&"c".repeat(4_000)),
        ];
        // Cap 2,000 leaves 1,500 text tokens; two responses are roughly 2,000.
        let (index, reason) = summary_anchor(&messages, 5, 2_000, 200_000, 8_000).expect("a boundary fits");
        assert!(index < 5, "shrunk from the anchor: {index}");
        let reason = reason.expect("the shrink is recorded");
        assert!(reason.contains("summary model window 8000"), "{reason}");
        assert!(reason.contains("main model window 200000"), "{reason}");
    }

    #[test]
    fn an_equal_or_larger_summary_model_keeps_the_anchor() {
        let messages = vec![user("q"), measured("a")];
        assert_eq!(summary_anchor(&messages, 1, 10_000, 200_000, 200_000), Some((1, None)));
        assert_eq!(summary_anchor(&messages, 1, 10_000, 200_000, 500_000), Some((1, None)));
    }

    #[test]
    fn nothing_fitting_means_no_precompute() {
        let messages = vec![user(&"q".repeat(2_000)), measured(&"a".repeat(4_000)), user("q"), measured("b")];
        assert_eq!(summary_anchor(&messages, 3, 100, 200_000, 8_000), None);
    }
}
