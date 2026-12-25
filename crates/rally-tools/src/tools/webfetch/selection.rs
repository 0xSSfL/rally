//! Targeted evidence selection over converted source text.
//!
//! Selection never rewrites source text: every result is an exact span of the
//! stored source, labelled with byte and line ranges. Paragraphs are the unit of
//! context so a quotation keeps its neighbouring qualifiers, negations and
//! attribution; footnotes referenced by a selected window are appended verbatim.

use regex::Regex;

pub const DEFAULT_PASSAGES: usize = 3;
pub const MAX_PASSAGES: usize = 10;
pub const MAX_MATCHES: usize = 50;
/// Hard ceiling for one evidence span; longer paragraphs are cut at sentence
/// boundaries around the match, never mid-character.
pub const MAX_EVIDENCE_BYTES: usize = 8 * 1024;
const MAX_TERMS: usize = 16;
const FOOTNOTE_LIMIT: usize = 3;

/// A byte range into the stored source, end exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn is_empty(&self) -> bool {
        self.end <= self.start
    }
}

/// 1-based inclusive line range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lines {
    pub start: usize,
    pub end: usize,
}

impl std::fmt::Display for Lines {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.start == self.end {
            write!(f, "line {}", self.start)
        } else {
            write!(f, "lines {}-{}", self.start, self.end)
        }
    }
}

/// One exact excerpt with its locator. `focus` is the matched span that must
/// survive budget truncation (the whole span for explicit range/section/full
/// reads, the query or regex hit for ranked retrieval).
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    pub span: Span,
    pub focus: Span,
    pub lines: Lines,
    pub label: String,
}

/// Why a selection produced no evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectError {
    InvalidPattern(String),
    NoMatch(String),
    EmptyRange,
    OutOfRange(String),
}

impl SelectError {
    pub fn message(&self) -> String {
        match self {
            SelectError::InvalidPattern(message) => format!("Invalid regular expression: {message}"),
            SelectError::NoMatch(message) => message.clone(),
            SelectError::EmptyRange => "The requested range is empty.".into(),
            SelectError::OutOfRange(message) => message.clone(),
        }
    }
}

impl std::fmt::Display for SelectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for SelectError {}

/// Start byte of every line, for byte offset to 1-based line lookup.
#[derive(Debug, Clone)]
pub struct LineIndex {
    starts: Vec<usize>,
    len: usize,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut starts = vec![0];
        for (index, byte) in text.bytes().enumerate() {
            if byte == b'\n' && index + 1 < text.len() {
                starts.push(index + 1);
            }
        }
        Self { starts, len: text.len() }
    }

    /// 1-based line containing `offset`.
    pub fn line_of(&self, offset: usize) -> usize {
        let offset = offset.min(self.len);
        match self.starts.binary_search(&offset) {
            Ok(index) => index + 1,
            Err(index) => index,
        }
    }

    pub fn lines(&self, span: Span) -> Lines {
        let last = span.end.saturating_sub(1).max(span.start);
        Lines { start: self.line_of(span.start), end: self.line_of(last) }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Largest character boundary not after `offset`.
pub fn floor_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

/// Smallest character boundary not before `offset`.
pub fn ceil_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset < text.len() && !text.is_char_boundary(offset) {
        offset += 1;
    }
    offset
}

fn line_end(text: &str, start: usize) -> usize {
    text[start..].find('\n').map(|index| start + index).unwrap_or(text.len())
}

/// A run of non-blank lines, as an exact source span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paragraph {
    pub span: Span,
}

pub fn paragraphs(text: &str) -> Vec<Paragraph> {
    let mut result = Vec::new();
    let mut start: Option<usize> = None;
    let mut last_end = 0;
    let mut line_start = 0;
    while line_start <= text.len() {
        let end = line_end(text, line_start);
        let line = &text[line_start..end];
        if line.trim().is_empty() {
            if let Some(start) = start.take() {
                result.push(Paragraph { span: Span { start, end: last_end } });
            }
        } else {
            start.get_or_insert(line_start);
            last_end = end;
        }
        if end == text.len() {
            break;
        }
        line_start = end + 1;
    }
    if let Some(start) = start {
        result.push(Paragraph { span: Span { start, end: last_end } });
    }
    result
}

fn evidence(text: &str, index: &LineIndex, span: Span, label: impl Into<String>) -> Evidence {
    let span = Span { start: floor_boundary(text, span.start), end: ceil_boundary(text, span.end) };
    Evidence { span, focus: span, lines: index.lines(span), label: label.into() }
}

/// Like [`evidence`], but records which part is the actual hit.
fn focused_evidence(text: &str, index: &LineIndex, span: Span, focus: Span, label: impl Into<String>) -> Evidence {
    let span = Span { start: floor_boundary(text, span.start), end: ceil_boundary(text, span.end) };
    let focus = Span {
        start: floor_boundary(text, focus.start).clamp(span.start, span.end),
        end: ceil_boundary(text, focus.end).clamp(span.start, span.end),
    };
    Evidence { span, focus, lines: index.lines(span), label: label.into() }
}

// ---------------------------------------------------------------- section

#[derive(Debug, Clone, PartialEq, Eq)]
struct Heading {
    line_start: usize,
    level: usize,
    title: String,
    number: Option<String>,
    markdown: bool,
}

fn heading_of(line: &str, line_start: usize) -> Option<Heading> {
    let trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix('#') {
        let hashes = 1 + trimmed[1..].chars().take_while(|c| *c == '#').count();
        if hashes <= 6 {
            let rest = &rest[hashes - 1..];
            if rest.is_empty() || rest.starts_with(' ') {
                return Some(Heading { line_start, level: hashes, title: rest.trim().to_string(), number: None, markdown: true });
            }
        }
        return None;
    }
    let number_text = trimmed.strip_prefix('§').map(str::trim_start).unwrap_or(trimmed);
    let marked = number_text.len() != trimmed.len();
    let digits = number_text.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || digits > 4 {
        return None;
    }
    let number = &number_text[..digits];
    let mut rest = &number_text[digits..];
    let mut dotted = false;
    if let Some(stripped) = rest.strip_prefix('.') {
        rest = stripped;
        dotted = true;
    }
    if rest.trim().is_empty() {
        // A bare number without a dot or section mark is more likely a page
        // number or list marker than a heading, so it is not a boundary.
        if !dotted && !marked {
            return None;
        }
        return Some(Heading { line_start, level: 99, title: String::new(), number: Some(number.to_string()), markdown: false });
    }
    None
}

fn normalize_locator(locator: &str) -> String {
    let mut text = locator.trim().to_lowercase();
    for prefix in ["section ", "§", "#"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim().to_string();
        }
    }
    text
}

fn matches_locator(title: &str, number: Option<&str>, locator: &str) -> bool {
    if let Some(number) = number {
        if number == locator {
            return true;
        }
    }
    let title = title.trim().to_lowercase();
    if title.is_empty() {
        return false;
    }
    if title == locator {
        return true;
    }
    // A word-boundary occurrence in the heading, not a substring of another word.
    let Some(position) = title.find(locator) else { return false };
    let before = title[..position].chars().next_back();
    let after = title[position + locator.len()..].chars().next();
    before.is_none_or(|c| !c.is_alphanumeric()) && after.is_none_or(|c| !c.is_alphanumeric())
}

/// Locate a section heading (markdown heading, `§ 335`, `335.`, or a numbered
/// title line) and return its exact body. The anchor whose body is largest wins,
/// which skips a table-of-contents entry in favour of the real section.
pub fn section(text: &str, index: &LineIndex, locator: &str) -> Result<Evidence, SelectError> {
    let locator = normalize_locator(locator);
    if locator.is_empty() {
        return Err(SelectError::NoMatch("Empty section locator.".into()));
    }
    let mut line_starts = Vec::new();
    let mut cursor = 0;
    while cursor <= text.len() {
        line_starts.push(cursor);
        let end = line_end(text, cursor);
        if end == text.len() {
            break;
        }
        cursor = end + 1;
    }
    // Every candidate anchor: heading matches, plus "335. Title" lines.
    let mut anchors: Vec<(usize, Option<Heading>)> = Vec::new();
    for &start in &line_starts {
        let end = line_end(text, start);
        let line = &text[start..end];
        if let Some(heading) = heading_of(line, start) {
            if matches_locator(&heading.title, heading.number.as_deref(), &locator) {
                anchors.push((start, Some(heading)));
            }
            continue;
        }
        let trimmed = line.trim();
        let digits = trimmed.chars().take_while(char::is_ascii_digit).count();
        if (1..=4).contains(&digits) && trimmed[digits..].starts_with('.') {
            let number = &trimmed[..digits];
            let title = trimmed[digits + 1..].trim();
            if matches_locator(title, Some(number), &locator) {
                anchors.push((start, None));
            }
        }
    }
    if anchors.is_empty() {
        return Err(SelectError::NoMatch(format!(
            "No section matching {} found. Use pattern or query instead, or read the full source.",
            crate::util::js::quote(&locator)
        )));
    }
    let mut best: Option<(usize, Span)> = None;
    for (anchor_start, anchor_heading) in anchors {
        let anchor_level = anchor_heading.as_ref().map(|h| h.level).unwrap_or(99);
        let anchor_markdown = anchor_heading.as_ref().is_some_and(|h| h.markdown);
        let mut end = text.len();
        let mut cursor = line_end(text, anchor_start);
        while cursor < text.len() {
            cursor += 1;
            let next_end = line_end(text, cursor);
            if let Some(next) = heading_of(&text[cursor..next_end], cursor) {
                let closes = if anchor_markdown { next.level <= anchor_level } else { (next.markdown && next.level <= 2) || next.number.is_some() };
                if closes {
                    end = cursor;
                    break;
                }
            }
            cursor = next_end;
        }
        // Trim trailing blank lines, keeping the exact body text.
        while end > anchor_start {
            let previous_end = floor_boundary(text, end.saturating_sub(1));
            if previous_end <= anchor_start {
                break;
            }
            let previous_start = text[..previous_end].rfind('\n').map(|i| i + 1).unwrap_or(0);
            if text[previous_start..previous_end].trim().is_empty() {
                end = previous_start;
            } else {
                break;
            }
        }
        while end > anchor_start && matches!(text.as_bytes()[end - 1], b'\n' | b'\r') {
            end -= 1;
        }
        let span = Span { start: anchor_start, end };
        let size = text[span.start..span.end].chars().filter(|c| !c.is_whitespace()).count();
        if best.as_ref().is_none_or(|(best_size, _)| size > *best_size) {
            best = Some((size, span));
        }
    }
    let Some((_, span)) = best else {
        return Err(SelectError::NoMatch(format!(
            "No section matching {} found. Use pattern or query instead, or read the full source.",
            crate::util::js::quote(&locator)
        )));
    };
    Ok(evidence(text, index, span, "section"))
}

// ---------------------------------------------------------------- pattern

/// Regex matches, each expanded to its paragraph (or a sentence window when the
/// paragraph is oversized). Overlapping windows merge into one exact excerpt.
pub fn pattern(text: &str, index: &LineIndex, pattern: &str, max: usize) -> Result<Vec<Evidence>, SelectError> {
    let regex = Regex::new(pattern).map_err(|error| SelectError::InvalidPattern(error.to_string()))?;
    let paragraphs = paragraphs(text);
    let mut found: Vec<Evidence> = Vec::new();
    for (number, matched) in regex.find_iter(text).take(MAX_MATCHES).enumerate() {
        let span = match_span(text, &paragraphs, matched.start(), matched.end());
        let focus = Span { start: matched.start(), end: matched.end() };
        push_merged(text, index, &mut found, span, focus, format!("match {}", number + 1));
    }
    if found.is_empty() {
        return Err(SelectError::NoMatch(format!("Pattern {} matched nothing.", crate::util::js::quote(pattern))));
    }
    found.truncate(max.max(1));
    Ok(found)
}

fn match_span(text: &str, paragraphs: &[Paragraph], start: usize, end: usize) -> Span {
    if let Some(paragraph) = paragraphs.iter().find(|p| p.span.start <= start && p.span.end >= end) {
        if paragraph.span.len() <= MAX_EVIDENCE_BYTES {
            return paragraph.span;
        }
    }
    sentence_window(text, start, end)
}

/// The sentence around `start..end`, widened one sentence each way when that
/// stays inside [`MAX_EVIDENCE_BYTES`].
fn sentence_window(text: &str, start: usize, end: usize) -> Span {
    let mut window_start = sentence_start(text, start);
    let mut window_end = sentence_end(text, end);
    // One more sentence of context on each side when it fits.
    let previous = sentence_start(text, window_start.saturating_sub(1));
    if previous < window_start && window_end - previous <= MAX_EVIDENCE_BYTES {
        window_start = previous;
    }
    let next = sentence_end(text, window_end.saturating_add(1).min(text.len()));
    if next > window_end && next - window_start <= MAX_EVIDENCE_BYTES {
        window_end = next;
    }
    // Still too long: keep the match and as much surrounding text as fits.
    if window_end - window_start > MAX_EVIDENCE_BYTES {
        let before = (MAX_EVIDENCE_BYTES / 2).min(start.saturating_sub(window_start));
        let after = MAX_EVIDENCE_BYTES.saturating_sub(before).min(window_end.saturating_sub(end));
        window_start = start - before;
        window_end = end + after;
        let cap = window_start.saturating_add(MAX_EVIDENCE_BYTES);
        if window_end > cap {
            window_end = cap;
        }
    }
    let end = window_end.max(window_start);
    Span { start: floor_boundary(text, window_start), end: ceil_boundary(text, end) }
}

fn is_sentence_end(character: char) -> bool {
    matches!(character, '.' | '!' | '?' | '\n')
}

fn boundary_after(text: &str, offset: usize) -> bool {
    text.as_bytes().get(offset).is_none_or(|byte| matches!(*byte, b' ' | b'\n' | b'\t' | b'\r'))
}

fn sentence_start(text: &str, at: usize) -> usize {
    let from = floor_boundary(text, at);
    let limit = floor_boundary(text, from.saturating_sub(MAX_EVIDENCE_BYTES));
    let slice = &text[limit..from];
    let mut best = 0;
    for (index, matched) in slice.match_indices(|character: char| is_sentence_end(character)) {
        let after = limit + index + matched.len();
        if boundary_after(text, after) || after == from {
            best = after;
        }
    }
    if best == 0 { limit } else { floor_boundary(text, best) }
}

fn sentence_end(text: &str, at: usize) -> usize {
    let from = ceil_boundary(text, at);
    let limit = floor_boundary(text, from.saturating_add(MAX_EVIDENCE_BYTES).min(text.len()));
    let slice = &text[from..limit];
    for (index, matched) in slice.match_indices(|character: char| is_sentence_end(character)) {
        let after = from + index + matched.len();
        if boundary_after(text, after) || after == limit {
            return ceil_boundary(text, after);
        }
    }
    limit
}

fn push_merged(text: &str, index: &LineIndex, found: &mut Vec<Evidence>, span: Span, focus: Span, label: String) {
    if let Some(last) = found.last_mut() {
        if span.start <= last.span.end {
            last.span = Span { start: last.span.start, end: last.span.end.max(span.end) };
            last.focus = Span { start: last.focus.start.min(focus.start), end: last.focus.end.max(focus.end) };
            last.lines = index.lines(last.span);
            return;
        }
    }
    found.push(focused_evidence(text, index, span, focus, label));
}

// ---------------------------------------------------------------- query

/// Query-relevant paragraphs, each widened by one paragraph on each side so
/// negation, attribution and competing views stay with the hit.
pub fn passages(text: &str, index: &LineIndex, query: &str, max: usize) -> Result<Vec<Evidence>, SelectError> {
    let query = query.trim();
    if query.is_empty() {
        return Err(SelectError::NoMatch("Empty query.".into()));
    }
    let lower_query = query.to_lowercase();
    let terms = terms(query);
    let paragraphs = paragraphs(text);
    let mut scored: Vec<(f64, usize)> = Vec::new();
    for (position, paragraph) in paragraphs.iter().enumerate() {
        let body = &text[paragraph.span.start..paragraph.span.end];
        if looks_like_boilerplate(body) && !body.to_lowercase().contains(&lower_query) {
            continue;
        }
        let score = score(body, &lower_query, &terms);
        if score > 0.0 {
            scored.push((score, position));
        }
    }
    if scored.is_empty() {
        return Err(SelectError::NoMatch(format!(
            "No passage matched query {}. Use a shorter query, or fetch the full source.",
            crate::util::js::quote(query)
        )));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let max = max.clamp(1, MAX_PASSAGES);
    let phrase = Regex::new(&format!("(?i){}", regex::escape(query))).ok();
    let term_regexes: Vec<Regex> = terms
        .iter()
        .filter_map(|term| Regex::new(&format!("(?i){}", regex::escape(term))).ok())
        .collect();
    let mut windows: Vec<(Span, Span, String)> = Vec::new();
    for (score, position) in scored.into_iter().take(max) {
        let first = position.saturating_sub(1);
        let last = (position + 1).min(paragraphs.len() - 1);
        let window = Span { start: paragraphs[first].span.start, end: paragraphs[last].span.end };
        // Center the bounded window on the actual query occurrence, not the
        // paragraph start, so a hit near the paragraph tail is never dropped.
        let focus = focus_span(text, paragraphs[position].span, phrase.as_ref(), &term_regexes);
        let span = clamp_around(text, window, focus);
        let label = format!("passage (score {score:.0})");
        if let Some((existing, existing_focus, _)) =
            windows.iter_mut().find(|(window, _, _)| span.start <= window.end && window.start <= span.end)
        {
            existing.start = existing.start.min(span.start);
            existing.end = existing.end.max(span.end);
            existing_focus.start = existing_focus.start.min(focus.start);
            existing_focus.end = existing_focus.end.max(focus.end);
        } else {
            windows.push((span, focus, label));
        }
    }
    windows.sort_by_key(|(span, _, _)| span.start);
    let mut found: Vec<Evidence> = windows
        .into_iter()
        .map(|(span, focus, label)| focused_evidence(text, index, span, focus, label))
        .collect();
    append_footnotes(text, index, &mut found);
    Ok(found)
}

/// The first occurrence of the exact query phrase, else of any query term, inside the hit paragraph.
fn focus_span(text: &str, paragraph: Span, phrase: Option<&Regex>, terms: &[Regex]) -> Span {
    let body = &text[paragraph.start..paragraph.end];
    let found = phrase
        .and_then(|regex| regex.find(body))
        .or_else(|| terms.iter().find_map(|regex| regex.find(body)));
    match found {
        Some(found) => Span { start: paragraph.start + found.start(), end: paragraph.start + found.end() },
        None => paragraph,
    }
}

/// At most [`MAX_EVIDENCE_BYTES`], centered on `focus` (or the nearest window edge).
fn clamp_around(text: &str, window: Span, focus: Span) -> Span {
    if window.len() <= MAX_EVIDENCE_BYTES {
        return window;
    }
    let focus = Span {
        start: focus.start.clamp(window.start, window.end),
        end: focus.end.clamp(window.start, window.end),
    };
    if focus.len() >= MAX_EVIDENCE_BYTES {
        let end = floor_boundary(text, focus.start.saturating_add(MAX_EVIDENCE_BYTES));
        return Span { start: focus.start, end: end.max(focus.start) };
    }
    let mut start = focus.start.saturating_sub(MAX_EVIDENCE_BYTES / 2).max(window.start);
    let mut end = start.saturating_add(MAX_EVIDENCE_BYTES).min(window.end);
    if end < focus.end {
        end = focus.end.min(window.end);
        start = end.saturating_sub(MAX_EVIDENCE_BYTES).max(window.start);
    }
    Span { start: floor_boundary(text, start), end: ceil_boundary(text, end) }
}

fn terms(query: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for word in query.split(|c: char| !c.is_alphanumeric()) {
        let word = word.to_lowercase();
        if !word.is_empty() && !terms.contains(&word) {
            terms.push(word);
        }
        if terms.len() >= MAX_TERMS {
            break;
        }
    }
    terms
}

fn score(haystack: &str, query_lower: &str, terms: &[String]) -> f64 {
    let lower = haystack.to_lowercase();
    let mut score = 0.0;
    for term in terms {
        let count = lower.matches(term.as_str()).count();
        if count > 0 {
            score += (count.min(5) as f64) * (1.0 + term.chars().count() as f64 * 0.2);
        }
    }
    if lower.contains(query_lower) {
        score += 25.0;
    }
    score
}

/// Only clearly navigational blocks are skipped as ranking candidates: short
/// runs of mostly link lines. Nothing is removed from the source itself.
fn looks_like_boilerplate(paragraph: &str) -> bool {
    let lines: Vec<&str> = paragraph.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    if lines.is_empty() {
        return true;
    }
    if lines.iter().all(|line| matches!(*line, "---" | "***" | "___")) {
        return true;
    }
    if lines.len() < 3 {
        return false;
    }
    let links = lines.iter().filter(|line| line.contains("](") || (line.starts_with('[') && line.contains("]: "))).count();
    let short = lines.iter().all(|line| line.chars().count() <= 100);
    links * 2 >= lines.len() && short
}

// ---------------------------------------------------------------- footnotes

fn append_footnotes(text: &str, index: &LineIndex, found: &mut Vec<Evidence>) {
    let marker = Regex::new(r"\[(\^)?(\d{1,3})\]").expect("static regex");
    let mut numbers: Vec<String> = Vec::new();
    for evidence in found.iter() {
        for capture in marker.captures_iter(&text[evidence.span.start..evidence.span.end]) {
            let number = capture[2].to_string();
            if !numbers.contains(&number) {
                numbers.push(number);
            }
        }
    }
    numbers.truncate(FOOTNOTE_LIMIT);
    let paragraphs = paragraphs(text);
    for number in numbers {
        // `[ \t]*`, not `\s*`: a definition starts on its own line, and the match
        // must not begin in the blank lines before its paragraph. Punctuation or
        // a horizontal space may follow the number (`[1]:`, `[1] text`, `1. text`).
        let definition = Regex::new(&format!(r"(?m)^[ \t]*\[?(\^)?{number}\]?(?:[.:)]|[ \t])")).expect("digits are safe");
        let Some(matched) = definition.find(text) else { continue };
        if found.iter().any(|e| e.span.start <= matched.start() && e.span.end >= matched.end()) {
            continue;
        }
        let paragraph = paragraphs
            .iter()
            .find(|p| p.span.start <= matched.start() && p.span.end >= matched.end())
            .map(|p| p.span)
            .unwrap_or_else(|| {
                // Never fall back to the marker alone: keep the definition's line.
                let start = text[..matched.start()].rfind('\n').map(|i| i + 1).unwrap_or(0);
                let end = text[matched.end()..].find('\n').map(|i| matched.end() + i).unwrap_or(text.len());
                Span { start, end }
            });
        // The whole footnote paragraph is kept (never a silent 600-byte cut); a
        // budget window is centered on the definition itself.
        found.push(focused_evidence(
            text,
            index,
            paragraph,
            Span { start: matched.start(), end: matched.end() },
            format!("footnote {number}"),
        ));
    }
}

// ---------------------------------------------------------------- range / full

/// An explicit byte range (snapped outward to character boundaries).
pub fn range(text: &str, index: &LineIndex, start: usize, end: usize) -> Result<Evidence, SelectError> {
    if start >= text.len() && !text.is_empty() {
        return Err(SelectError::OutOfRange(format!("Range start {start} is past the end of the source ({} bytes).", text.len())));
    }
    let start = floor_boundary(text, start);
    let end = ceil_boundary(text, end.min(text.len()));
    if end <= start {
        return Err(SelectError::EmptyRange);
    }
    Ok(evidence(text, index, Span { start, end }, "range"))
}

/// One page of the full source.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub evidence: Evidence,
    /// Byte offset to continue from, when the source has more text.
    pub next: Option<usize>,
}

pub fn page(text: &str, index: &LineIndex, offset: usize, limit: usize) -> Result<Page, SelectError> {
    let start = floor_boundary(text, offset);
    if start >= text.len() && !text.is_empty() {
        return Err(SelectError::OutOfRange(format!("Offset {offset} is past the end of the source ({} bytes).", text.len())));
    }
    if text.is_empty() {
        return Ok(Page { evidence: evidence(text, index, Span { start: 0, end: 0 }, "full"), next: None });
    }
    let limit = limit.max(1);
    let mut end = floor_boundary(text, start.saturating_add(limit).min(text.len()));
    if end <= start {
        end = ceil_boundary(text, start + 1);
    }
    let next = (end < text.len()).then_some(end);
    Ok(Page { evidence: evidence(text, index, Span { start, end }, "full"), next })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "# One\n\nAlpha paragraph.\n\n335.\n\nCheers for Physics!\nEveryone is furthest from himself.\nIt is not a small thing.\n\n336.\n\nNext section.\n";

    #[test]
    fn spans_snap_to_character_boundaries() {
        let text = "aé🌍b";
        assert_eq!(floor_boundary(text, 2), 1);
        assert_eq!(ceil_boundary(text, 2), 3);
        assert_eq!(floor_boundary(text, 6), 3);
        let index = LineIndex::new(text);
        let range = range(text, &index, 1, 5).unwrap();
        assert_eq!(&text[range.span.start..range.span.end], "é🌍");
    }

    #[test]
    fn sections_stop_at_the_next_numbered_heading() {
        let index = LineIndex::new(SOURCE);
        let found = section(SOURCE, &index, "335").unwrap();
        assert_eq!(&SOURCE[found.span.start..found.span.end], "335.\n\nCheers for Physics!\nEveryone is furthest from himself.\nIt is not a small thing.");
        assert!(section(SOURCE, &index, "999").is_err());
    }

    #[test]
    fn patterns_keep_the_whole_paragraph() {
        let index = LineIndex::new(SOURCE);
        let found = pattern(SOURCE, &index, "not a small", 5).unwrap();
        assert_eq!(found.len(), 1);
        assert!(SOURCE[found[0].span.start..found[0].span.end].contains("It is not a small thing."));
        assert!(SOURCE[found[0].span.start..found[0].span.end].contains("Everyone is furthest"));
        assert!(pattern(SOURCE, &index, "(", 5).is_err());
        assert!(pattern(SOURCE, &index, "absent", 5).is_err());
    }

    #[test]
    fn queries_rank_and_widen() {
        let index = LineIndex::new(SOURCE);
        let found = passages(SOURCE, &index, "furthest himself", 3).unwrap();
        assert!(!found.is_empty());
        assert!(SOURCE[found[0].span.start..found[0].span.end].contains("Everyone is furthest from himself."));
        assert!(passages(SOURCE, &index, "zzz", 3).is_err());
    }

    #[test]
    fn unicode_slices_are_boundary_safe() {
        let text = "335.\n\nمرحبا 🌍 漢字";
        let index = LineIndex::new(text);
        let found = section(text, &index, "335").unwrap();
        assert_eq!(&text[found.span.start..found.span.end], text);

        let long = format!("{}TARGET{}", "漢".repeat(20_000), "x".repeat(20_000));
        let index = LineIndex::new(&long);
        let found = pattern(&long, &index, "TARGET", 1).unwrap();
        assert!(found[0].span.start <= 60_000);
        assert!(found[0].span.end >= 60_006);
        assert!(found[0].focus.end > found[0].focus.start);
    }

    #[test]
    fn footnotes_start_at_the_definition_line() {
        let text = "Claim one [1].\n\nUnrelated.\n\n[1]: The definition body.\n";
        let index = LineIndex::new(text);
        let found = passages(text, &index, "claim", 1).unwrap();
        let footnote = found.iter().find(|e| e.label.starts_with("footnote")).expect("footnote kept");
        assert_eq!(footnote.span.start, text.find("[1]:").unwrap(), "the blank lines before the paragraph are not consumed");
        assert!(text[footnote.span.start..footnote.span.end].contains("The definition body."));
    }

    #[test]
    fn markdown_footnotes_are_found() {
        let text = "Claim [^2] here.\n\nSeparator.\n\n[^2]: A markdown note with a qualifier.\n";
        let index = LineIndex::new(text);
        let found = passages(text, &index, "claim", 1).unwrap();
        let footnote = found.iter().find(|e| e.label == "footnote 2").expect("markdown footnote kept");
        assert!(text[footnote.span.start..footnote.span.end].contains("A markdown note with a qualifier."));
    }

    #[test]
    fn paging_is_exact_and_terminates() {
        let index = LineIndex::new(SOURCE);
        let first = page(SOURCE, &index, 0, 10).unwrap();
        assert_eq!(first.evidence.span, Span { start: 0, end: 10 });
        assert_eq!(first.next, Some(10));
        let last = page(SOURCE, &index, SOURCE.len() - 3, 100).unwrap();
        assert_eq!(&SOURCE[last.evidence.span.start..last.evidence.span.end], &SOURCE[SOURCE.len() - 3..]);
        assert_eq!(last.next, None);
    }
}
