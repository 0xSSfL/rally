//! Tool-output compression (Division 6). On by default; opt out with
//! `RALLY_TOOL_COMPRESSION=0` (or `false`/`no`/`off`).
//!
//! Extends, and does not duplicate, existing behaviour:
//! - PR #92 observation masking (separate change; not reimplemented here).
//! - `tool_output::truncate`: head-only preview at 2000 lines / 50 KiB, full
//!   text saved to a retained file. Here: head+tail+error extraction at a
//!   much smaller budget, only when the full text stays recoverable.
//! - shell capture (`shell::result::capture_tail_of`): tail-only 50 KiB.
//!   Here: the already-captured text is compressed further, but ONLY when a
//!   saved output file exists, so the model can always re-read the full text
//!   instead of re-running a possibly non-idempotent command.
//! - grep: first-100 matches verbatim. Here: exact per-file counts, top
//!   files, duplicate-line collapse, first matches per file.
//! - read: every repeat returns the full page. Here: an unchanged repeat in
//!   the same session returns a stub once; repeating the identical read again
//!   returns the full page (escape hatch after context compaction).
//!
//! Correctness contract: every compressed form states what was omitted and
//! how to get the full output back (narrower grep / raise `limit`, identical
//! re-read, or read the saved output file). Counts shown are exact for the
//! returned set; nothing is paraphrased by a model.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const ENV_VAR: &str = "RALLY_TOOL_COMPRESSION";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompressionConfig {
    pub enabled: bool,
    /// Grep summaries only kick in at/above this many returned matches.
    pub grep_min_matches: usize,
    /// Match groups shown per file in a grep summary.
    pub grep_per_file: usize,
    /// Files detailed in a grep summary; the rest are count-only.
    pub grep_top_files: usize,
    /// Read dedupe only for pages at least this large (stub must be worth it).
    pub read_min_bytes: usize,
    /// Bash/generic compressed budget.
    pub bash_max_bytes: usize,
    pub bash_max_lines: usize,
}

impl Default for CompressionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            grep_min_matches: 30,
            grep_per_file: 3,
            grep_top_files: 10,
            read_min_bytes: 2_048,
            bash_max_bytes: 12_288,
            bash_max_lines: 200,
        }
    }
}

impl CompressionConfig {
    pub fn enabled() -> Self {
        Self::default()
    }
    /// The explicit opt-out configuration (legacy uncompressed output).
    pub fn disabled() -> Self {
        Self { enabled: false, ..Self::default() }
    }
    pub fn from_env() -> Self {
        Self { enabled: parse_enabled(std::env::var(ENV_VAR).ok().as_deref()), ..Self::default() }
    }
}

/// Default-on env switch: only an explicit `0`/`false`/`no`/`off` opts out.
pub fn parse_enabled(value: Option<&str>) -> bool {
    !matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "false" | "no" | "off"))
}

/// Rough token estimate for reporting only (bytes/4, ceiling). Not a tokenizer.
pub fn estimate_tokens(bytes: usize) -> usize {
    bytes.div_ceil(4)
}

/// FNV-1a 64. Stable across runs/platforms (unlike `DefaultHasher` keying
/// assumptions); used for change detection and hashline anchors, not security.
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn cap_line(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim_end_matches(['\n', '\r']);
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let cut: String = trimmed.chars().take(max_chars).collect();
    format!("{cut}…")
}

// ---------------------------------------------------------------- grep

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrepMatch {
    pub path: String,
    pub line: u64,
    pub text: String,
}

/// Smart grep summary. `None` = caller keeps the verbatim format (disabled,
/// or few enough matches that verbatim is already cheap and lossless).
pub fn summarize_grep(matches: &[GrepMatch], truncated: bool, cfg: &CompressionConfig) -> Option<String> {
    if !cfg.enabled || matches.len() < cfg.grep_min_matches.max(1) {
        return None;
    }
    // Group by file, first-seen order, exact counts.
    let mut order: Vec<&str> = Vec::new();
    let mut by_file: HashMap<&str, Vec<&GrepMatch>> = HashMap::new();
    for m in matches {
        if !by_file.contains_key(m.path.as_str()) {
            order.push(m.path.as_str());
        }
        by_file.entry(m.path.as_str()).or_default().push(m);
    }
    let mut ranked: Vec<&str> = order.clone();
    ranked.sort_by(|a, b| by_file[b].len().cmp(&by_file[a].len()).then_with(|| a.cmp(b)));

    let mut out = String::new();
    out.push_str(&format!(
        "[compressed grep: {} matches in {} files{}]\n",
        matches.len(),
        order.len(),
        if truncated { " (search hit its limit; counts cover returned matches only)" } else { "" }
    ));
    let top: Vec<String> = ranked.iter().take(cfg.grep_top_files).map(|p| format!("{p} ({})", by_file[p].len())).collect();
    out.push_str(&format!("Top files: {}\n", top.join(", ")));

    let mut shown = 0usize;
    for path in ranked.iter().take(cfg.grep_top_files) {
        let file_matches = &by_file[path];
        out.push_str(&format!("\n{path}: ({} matches)\n", file_matches.len()));
        // Collapse identical match text (context collapse): one entry, all lines.
        let mut groups: Vec<(String, Vec<u64>)> = Vec::new();
        for m in file_matches {
            let text = cap_line(&m.text, 160);
            match groups.iter_mut().find(|(t, _)| *t == text) {
                Some((_, lines)) => lines.push(m.line),
                None => groups.push((text, vec![m.line])),
            }
        }
        for (text, lines) in groups.iter().take(cfg.grep_per_file) {
            shown += lines.len();
            let where_ = lines.iter().take(6).map(u64::to_string).collect::<Vec<_>>().join(",");
            let more = if lines.len() > 6 { format!(",+{} more", lines.len() - 6) } else { String::new() };
            out.push_str(&format!("  Line {where_}{more}: {text}\n"));
        }
        let hidden_groups = groups.len().saturating_sub(cfg.grep_per_file);
        if hidden_groups > 0 {
            out.push_str(&format!("  … {hidden_groups} more distinct match lines in this file\n"));
        }
    }
    let omitted = matches.len() - shown;
    out.push_str(&format!(
        "\n[{omitted} matches not shown. Full results: re-run grep with a narrower pattern/path, `path` set to one file above, or a higher `limit`.]"
    ));
    Some(out)
}

// ---------------------------------------------------------------- read dedupe

struct ReadEntry {
    hash: u64,
    len: usize,
    stubbed: bool,
}

/// Per-session unchanged-read dedupe. Key includes offset/limit, so paging
/// through a file is never stubbed; only an identical repeat page is.
#[derive(Default)]
pub struct ReadDedupe {
    entries: HashMap<String, ReadEntry>,
    cap: usize,
}

impl ReadDedupe {
    pub fn new() -> Self {
        Self { entries: HashMap::new(), cap: 512 }
    }

    /// `Some(stub)` replaces the page; `None` returns it in full. After a
    /// stub, the next identical read returns full content and re-arms, so
    /// the model can always recover the text (e.g. after compaction).
    pub fn check(&mut self, key: &str, content: &str, cfg: &CompressionConfig) -> Option<String> {
        if !cfg.enabled || content.len() < cfg.read_min_bytes {
            return None;
        }
        let hash = content_hash(content.as_bytes());
        match self.entries.get_mut(key) {
            Some(entry) if entry.hash == hash && entry.len == content.len() => {
                if entry.stubbed {
                    entry.stubbed = false;
                    None
                } else {
                    entry.stubbed = true;
                    Some(format!(
                        "[unchanged since previous read in this session: {} bytes, hash {:016x}. \
                         Content omitted to save context. To get the full text, repeat this exact read \
                         (same path/offset/limit) or read a different range.]",
                        content.len(),
                        hash
                    ))
                }
            }
            _ => {
                if self.entries.len() >= self.cap {
                    self.entries.clear();
                }
                self.entries.insert(key.to_string(), ReadEntry { hash, len: content.len(), stubbed: false });
                None
            }
        }
    }
}

fn global_dedupe() -> &'static Mutex<ReadDedupe> {
    static DEDUPE: OnceLock<Mutex<ReadDedupe>> = OnceLock::new();
    DEDUPE.get_or_init(|| Mutex::new(ReadDedupe::new()))
}

/// Process-wide dedupe used by the read tool, keyed by session + page.
pub fn read_dedupe_check(
    session_id: &str,
    path: &str,
    offset: Option<i64>,
    limit: Option<usize>,
    content: &str,
    cfg: &CompressionConfig,
) -> Option<String> {
    if !cfg.enabled {
        return None;
    }
    let key = format!("{session_id}\0{path}\0{offset:?}\0{limit:?}");
    global_dedupe().lock().ok()?.check(&key, content, cfg)
}

// ---------------------------------------------------------------- bash / generic

fn is_error_line(lower: &str) -> bool {
    ["error", "failed", "failure", "panic", "fatal", "exception", "traceback", "warning:"]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Collapse runs of identical consecutive lines into `line (×N)`.
fn collapse_consecutive(lines: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut run = 1usize;
    for (i, line) in lines.iter().enumerate() {
        if i + 1 < lines.len() && lines[i + 1] == *line {
            run += 1;
            continue;
        }
        if run > 1 {
            out.push(format!("{} (×{run})", cap_line(line, 300)));
        } else {
            out.push(cap_line(line, 300));
        }
        run = 1;
    }
    out
}

/// Head + tail + extracted error/warning lines within budget.
/// `full_hint` must say where the complete output lives (saved file path);
/// callers must not compress output whose full text is unrecoverable.
/// `None` = disabled, already small, or compression would not shrink it.
pub fn summarize_bash(text: &str, cfg: &CompressionConfig, full_hint: Option<&str>) -> Option<String> {
    if !cfg.enabled {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    if text.len() <= cfg.bash_max_bytes && lines.len() <= cfg.bash_max_lines {
        return None;
    }
    // Error extraction over the whole text, deduped, with original line numbers.
    let mut errors: Vec<String> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if errors.len() >= 20 {
            break;
        }
        if is_error_line(&line.to_lowercase()) {
            let entry = format!("{}: {}", i + 1, cap_line(line, 300));
            if !errors.iter().any(|e: &String| e.split_once(": ").map(|(_, t)| t) == entry.split_once(": ").map(|(_, t)| t)) {
                errors.push(entry);
            }
        }
    }

    let mut head_n = (cfg.bash_max_lines / 3).max(1);
    let mut tail_n = (cfg.bash_max_lines / 3).max(1);
    loop {
        let head_end = head_n.min(lines.len());
        let tail_start = lines.len().saturating_sub(tail_n).max(head_end);
        let omitted = tail_start - head_end;
        let mut out = String::new();
        out.push_str(&format!("[compressed output: {} lines, {} bytes]\n", lines.len(), text.len()));
        out.push_str(&collapse_consecutive(&lines[..head_end]).join("\n"));
        if omitted > 0 {
            out.push_str(&format!("\n… [{omitted} lines omitted] …\n"));
        }
        if tail_start < lines.len() {
            out.push_str(&collapse_consecutive(&lines[tail_start..]).join("\n"));
        }
        if !errors.is_empty() {
            out.push_str(&format!("\n[error/warning lines]\n{}", errors.join("\n")));
        }
        match full_hint {
            Some(hint) => out.push_str(&format!("\n[full output: {hint}]")),
            None => out.push_str("\n[full output not retained; re-run with output filtered, e.g. piped through grep/head]"),
        }
        if out.len() <= cfg.bash_max_bytes || (head_n <= 1 && tail_n <= 1) {
            return (out.len() < text.len()).then_some(out);
        }
        head_n = (head_n / 2).max(1);
        tail_n = (tail_n / 2).max(1);
    }
}

// ---------------------------------------------------------------- hashline

/// Hashline anchor format: `12#a3f9c1` = line 12 whose content hashes to
/// `a3f9c1` (24-bit FNV-1a of the line, newline excluded). An edit can then
/// reference `12#a3f9c1` instead of repeating the whole `oldString` block,
/// and the anchor is verifiable before applying: if the file moved, a unique
/// hash match elsewhere resolves the new line; a mismatch/ambiguity fails
/// closed instead of editing the wrong place. Format + verification only —
/// wiring into the edit matcher is a separate, separately-reviewed change.
pub fn line_hash(line: &str) -> String {
    format!("{:06x}", content_hash(line.trim_end_matches(['\n', '\r']).as_bytes()) & 0xff_ffff)
}

pub fn hashline_format(content: &str, start_line: usize) -> String {
    content
        .lines()
        .enumerate()
        .map(|(i, line)| {
            let n = start_line + i;
            format!("{n}#{}: {line}", line_hash(line))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn parse_anchor(anchor: &str) -> Option<(usize, &str)> {
    let (line, hash) = anchor.trim().split_once('#')?;
    Some((line.parse().ok()?, hash))
}

/// Resolve an anchor against current content: exact line first, else a
/// unique hash match anywhere (line moved). `None` = stale or ambiguous.
pub fn resolve_anchor(content: &str, anchor: &str) -> Option<usize> {
    let (line_no, hash) = parse_anchor(anchor)?;
    let lines: Vec<&str> = content.lines().collect();
    if line_no >= 1 && line_no <= lines.len() && line_hash(lines[line_no - 1]) == hash {
        return Some(line_no);
    }
    let hits: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| line_hash(l) == hash)
        .map(|(i, _)| i + 1)
        .collect();
    match hits.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> CompressionConfig {
        CompressionConfig::enabled()
    }

    fn matches(n_files: usize, per_file: usize) -> Vec<GrepMatch> {
        (0..n_files)
            .flat_map(|f| {
                (0..per_file).map(move |i| GrepMatch {
                    path: format!("src/f{f}.rs"),
                    line: (i * 10 + 1) as u64,
                    text: format!("let x{i} = compute_{f}();"),
                })
            })
            .collect()
    }

    #[test]
    fn enabled_by_default_and_env_opt_out_parsing() {
        assert!(CompressionConfig::default().enabled);
        assert!(parse_enabled(None) && parse_enabled(Some("1")) && parse_enabled(Some(" true ")));
        for off in ["0", "false", "FALSE", "no", "off", " off "] {
            assert!(!parse_enabled(Some(off)), "{off}");
        }
        assert!(summarize_grep(&matches(10, 10), false, &CompressionConfig::disabled()).is_none());
        assert!(summarize_bash(&"x\n".repeat(5000), &CompressionConfig::disabled(), None).is_none());
    }

    #[test]
    fn grep_summary_counts_top_and_omitted_are_exact() {
        let m = matches(20, 10); // 200 matches, 20 files
        let out = summarize_grep(&m, true, &cfg()).unwrap();
        assert!(out.contains("200 matches in 20 files"), "{out}");
        assert!(out.contains("counts cover returned matches only"));
        assert!(out.contains("src/f0.rs (10)"));
        // 10 files detailed × 3 groups × 1 line each = 30 shown, 170 omitted.
        assert!(out.contains("[170 matches not shown."), "{out}");
        assert!(out.contains("higher `limit`"), "re-request path stated");
        assert!(out.len() < m.iter().map(|x| x.text.len() + x.path.len()).sum::<usize>());
    }

    #[test]
    fn grep_collapses_identical_match_text() {
        let mut m = matches(1, 40);
        for x in &mut m {
            x.text = "use std::fmt;".into();
        }
        let out = summarize_grep(&m, false, &cfg()).unwrap();
        assert!(out.contains("Line 1,11,21,31,41,51,+34 more: use std::fmt;"), "{out}");
        assert!(out.contains("[0 matches not shown."), "{out}");
    }

    #[test]
    fn grep_below_threshold_stays_verbatim() {
        assert!(summarize_grep(&matches(2, 5), false, &cfg()).is_none());
    }

    #[test]
    fn read_dedupe_stub_then_full_escape_hatch() {
        let mut d = ReadDedupe::new();
        let page = "line\n".repeat(1000);
        assert!(d.check("k", &page, &cfg()).is_none(), "first read full");
        let stub = d.check("k", &page, &cfg()).expect("repeat stubbed");
        assert!(stub.contains("unchanged since previous read") && stub.contains("repeat this exact read"));
        assert!(stub.len() < page.len() / 10);
        assert!(d.check("k", &page, &cfg()).is_none(), "identical re-read forces full");
        assert!(d.check("k", &page, &cfg()).is_some(), "re-armed after full");
    }

    #[test]
    fn read_dedupe_changed_or_small_or_other_page_never_stubbed() {
        let mut d = ReadDedupe::new();
        let page = "a".repeat(3000);
        assert!(d.check("k", &page, &cfg()).is_none());
        assert!(d.check("k", &"b".repeat(3000), &cfg()).is_none(), "changed content full");
        assert!(d.check("other-offset", &"b".repeat(3000), &cfg()).is_none());
        assert!(d.check("small", "tiny", &cfg()).is_none());
        assert!(d.check("small", "tiny", &cfg()).is_none());
    }

    #[test]
    fn bash_head_tail_errors_and_budget() {
        let mut text = String::from("starting build\n");
        for i in 0..3000 {
            text.push_str(&format!("compiling module {i}\n"));
        }
        text.push_str("error[E0308]: mismatched types\nwarning: unused variable\n");
        for i in 0..500 {
            text.push_str(&format!("linking {i}\n"));
        }
        text.push_str("BUILD FAILED\n");
        let out = summarize_bash(&text, &cfg(), Some("saved to /tmp/tool_x; read it for full output")).unwrap();
        assert!(out.contains("starting build"), "head kept");
        assert!(out.contains("BUILD FAILED"), "tail kept");
        assert!(out.contains("error[E0308]"), "error extracted: {out}");
        assert!(out.contains("lines omitted"));
        assert!(out.contains("saved to /tmp/tool_x"), "full-output path stated");
        assert!(out.len() <= cfg().bash_max_bytes, "{} bytes", out.len());
        assert!(out.len() * 4 < text.len(), "at least 4x smaller");
    }

    #[test]
    fn bash_small_or_disabled_unchanged_and_repeats_collapsed() {
        assert!(summarize_bash("hello\n", &cfg(), None).is_none());
        let text = "same line\n".repeat(4000);
        let out = summarize_bash(&text, &cfg(), None).unwrap();
        assert!(out.contains("(×"), "consecutive repeats collapsed: {out}");
        assert!(out.len() < 1000);
    }

    #[test]
    fn hashline_roundtrip_moved_and_stale() {
        let content = "fn a() {}\nfn b() {}\nfn c() {}\n";
        let formatted = hashline_format(content, 1);
        let anchor = formatted.lines().nth(1).unwrap().split(':').next().unwrap().to_string();
        assert_eq!(resolve_anchor(content, &anchor), Some(2));
        // Line moved down by an inserted header: unique hash still resolves.
        assert_eq!(resolve_anchor(&format!("// header\n{content}"), &anchor), Some(3));
        // Content changed: stale anchor fails closed.
        assert_eq!(resolve_anchor("fn a() {}\nfn B() {}\n", &anchor), None);
        // Ambiguous duplicate lines fail closed when the anchored line moved.
        let dup = "x\nx\n";
        let a = format!("1#{}", line_hash("x"));
        assert_eq!(resolve_anchor(dup, &a), Some(1), "exact line wins");
        assert_eq!(resolve_anchor(&format!("y\n{dup}"), &a), None, "ambiguous after move");
        assert_eq!(parse_anchor("nope"), None);
    }

    #[test]
    fn token_estimate_is_bytes_over_four() {
        assert_eq!(estimate_tokens(0), 0);
        assert_eq!(estimate_tokens(1), 1);
        assert_eq!(estimate_tokens(400), 100);
    }
}
