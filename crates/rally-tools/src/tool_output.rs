//! Generic output bounding (`core/src/tool-output.ts`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use rally_schema::ToolContent;
use serde_json::Value;

use crate::tool::{ToolConfig, ToolResult};

pub const MAX_LINES: usize = 2_000;
pub const MAX_BYTES: usize = 50 * 1024;
pub const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
pub const DIRECTORY: &str = "tool-output";

/// The per-tool byte budget `grep` and `glob` apply to their own text (HO-05).
///
/// `tool_output.grep_max_bytes` when configured, else [`MAX_BYTES`]. `0` is
/// the documented rollback: no per-tool cap, and the tool keeps its legacy
/// metadata so the generic bound still skips it.
pub fn search_max_bytes(config: &ToolConfig) -> usize {
    config.tool_output_grep_max_bytes.unwrap_or(MAX_BYTES)
}

/// Whether the per-tool search cap is disabled (the legacy behaviour).
pub fn search_cap_disabled(config: &ToolConfig) -> bool {
    search_max_bytes(config) == 0
}

/// A tool's own bounded text: the model-facing text (marker included) fits in
/// the budget, and the full text is saved through the tool-output artifact
/// mechanism when it does not.
#[derive(Debug, Clone)]
pub struct BoundedText {
    pub text: String,
    /// Whether the text was actually cut (never true for a result that fits).
    pub bounded: bool,
    /// Where the full text was saved, when it was cut and the save worked.
    pub output_path: Option<PathBuf>,
    /// Bytes of the full text that the model does not receive.
    pub omitted_bytes: usize,
}

/// Bound `full` to `max_bytes` UTF-8 bytes, marker included, cutting on a
/// character boundary and saving the full text when `data` is writable.
/// `max_bytes == 0` means no bound (the legacy behaviour).
pub fn bound_text(full: &str, max_bytes: usize, data: &Path) -> BoundedText {
    if max_bytes == 0 || full.len() <= max_bytes {
        return BoundedText { text: full.to_string(), bounded: false, output_path: None, omitted_bytes: 0 };
    }
    let output_path = save(data, full.as_bytes(), ".txt").ok();
    let saved = match &output_path {
        Some(path) => format!("full output saved to {}", path.display()),
        None => "full output could not be saved".to_string(),
    };
    let mut cut = max_bytes;
    for _ in 0..4 {
        while cut > 0 && !full.is_char_boundary(cut) {
            cut -= 1;
        }
        let omitted = full.len() - cut;
        let marker = format!("\n[Output truncated to {max_bytes} bytes ({omitted} omitted); {saved}]");
        if cut + marker.len() <= max_bytes {
            return BoundedText { text: format!("{}{marker}", &full[..cut]), bounded: true, output_path, omitted_bytes: omitted };
        }
        let next = max_bytes.saturating_sub(marker.len());
        if next >= cut {
            break;
        }
        cut = next;
    }
    // A cap too small for the marker: keep as much of a short marker as fits.
    let marker = format!("[Output truncated: {} bytes omitted]", full.len());
    let mut cut = max_bytes.min(marker.len());
    while cut > 0 && !marker.is_char_boundary(cut) {
        cut -= 1;
    }
    BoundedText { text: marker[..cut].to_string(), bounded: true, output_path, omitted_bytes: full.len() }
}

/// The most nested CodeMode output one program may keep, across all of its calls.
pub const NESTED_AGGREGATE_BYTES: usize = 4 * MAX_BYTES;

/// One CodeMode program's remaining nested-output budget.
///
/// A nested tool result becomes a value inside the program, where it is no longer
/// individually visible to the generic bound. Each call's program-visible value is
/// therefore bounded here by the per-call cap and by what the program has left, and
/// the full text goes through the same tool-output artifact mechanism. Once the
/// aggregate is spent the program gets a marker instead of the value.
#[derive(Debug)]
pub struct NestedBudget {
    remaining: usize,
}

impl Default for NestedBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl NestedBudget {
    pub fn new() -> Self {
        Self { remaining: NESTED_AGGREGATE_BYTES }
    }

    /// A budget with an explicit aggregate cap (tests, or a future config).
    pub fn with_limit(bytes: usize) -> Self {
        Self { remaining: bytes }
    }

    pub fn remaining(&self) -> usize {
        self.remaining
    }

    /// Bound one nested result's program-visible value. `per_call` is the tool-output
    /// byte cap (0 means no per-call cap; the aggregate still applies).
    pub fn bound(&mut self, value: Value, per_call: usize, data: &Path) -> Value {
        let text = match &value {
            Value::String(text) => text.clone(),
            other => serde_json::to_string(other).unwrap_or_default(),
        };
        if self.remaining == 0 {
            return Value::String(format!(
                "[Nested tool output budget exhausted ({NESTED_AGGREGATE_BYTES} bytes per program); this result was not passed to the program.]"
            ));
        }
        let per_call = if per_call == 0 { usize::MAX } else { per_call };
        let allowed = per_call.min(self.remaining);
        if text.len() <= allowed {
            self.remaining -= text.len();
            return value;
        }
        let bounded = bound_text(&text, allowed, data);
        self.remaining = self.remaining.saturating_sub(bounded.text.len());
        Value::String(bounded.text)
    }
}

pub fn file_name() -> String {
    format!("tool_{}", rally_schema::id::create(false, None))
}

pub fn directory(data: &Path) -> PathBuf {
    data.join(DIRECTORY)
}

/// `ToolOutput.save`: writes bytes the model cannot receive inline to a retained file and returns its path.
pub fn save(data: &Path, bytes: &[u8], extension: &str) -> std::io::Result<PathBuf> {
    let dir = directory(data);
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{}{extension}", file_name()));
    std::fs::write(&file, bytes)?;
    Ok(file)
}

/// `ToolOutput.truncate`. Applied by the session runner after every local tool execution. A result that declares
/// [`crate::tool::OutputBound::Bounded`] is exempt (the tool already bounded itself); everything else is cut at
/// the line or byte limit, with the marker counted inside `max_bytes`. When the full output can't be saved, the
/// preview is kept and the marker says why; `outputPath` is then left out.
pub fn truncate(result: ToolResult, max_lines: usize, max_bytes: usize, data: &Path) -> ToolResult {
    truncate_with(result, max_lines, max_bytes, data, false)
}

/// [`truncate`] with the one-release rollback chosen explicitly, so tests (and a caller with a real config
/// value) do not depend on the process environment.
pub fn truncate_with(result: ToolResult, max_lines: usize, max_bytes: usize, data: &Path, legacy_presence_check: bool) -> ToolResult {
    if legacy_presence_check {
        // One-release rollback (the plan's rollback clause): the old presence check.
        if result.metadata.as_ref().is_some_and(|m| m.contains_key("truncated")) {
            return result;
        }
    } else if result.bound().is_bounded() {
        return result;
    }
    // A line break joins text parts unless the text before already ends in one.
    let mut text = String::new();
    for item in &result.content {
        let ToolContent::Text { text: part } = item else { continue };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(part);
    }
    let total_lines = count_lines(&text);
    if total_lines <= max_lines && text.len() <= max_bytes {
        let mut metadata = result.metadata.clone().unwrap_or_default();
        // A tool that already reported truncation keeps its report.
        if !metadata.contains_key("truncated") {
            metadata.insert("truncated".into(), Value::Bool(false));
        }
        return ToolResult { metadata: Some(metadata), ..result };
    }

    let dir = directory(data);
    let file = dir.join(file_name());
    let failure = match std::fs::create_dir_all(&dir) {
        Err(error) => Some(node_error(&error, "mkdir", &dir)),
        Ok(()) => std::fs::write(&file, &text).err().map(|error| node_error(&error, "open", &file)),
    };
    if let Some(failure) = &failure {
        tracing::warn!(file = %file.display(), cause = %failure, "failed to save full tool output");
    }
    let saved = match &failure {
        None => format!("full output saved to {}", file.to_string_lossy()),
        Some(failure) => format!("full output could not be saved: {failure}"),
    };
    // The marker is counted inside `max_bytes`: cut, size the marker for that cut, and shrink until both fit.
    let (shown_end, marker) = bounded_cut(&text, max_lines, max_bytes, total_lines, &saved);

    let mut bounded: Vec<ToolContent> = Vec::new();
    let mut remaining = shown_end;
    let mut separator = false;
    let mut marked = false;
    for item in &result.content {
        let ToolContent::Text { text } = item else {
            bounded.push(item.clone());
            continue;
        };
        if separator && remaining > 0 {
            remaining -= 1;
        }
        separator = !text.is_empty() && !text.ends_with('\n');
        if !marked && remaining >= text.len() {
            bounded.push(item.clone());
            remaining -= text.len();
            continue;
        }
        if remaining > 0 {
            bounded.push(ToolContent::Text { text: text[..remaining].to_string() });
        }
        if !marked && !marker.is_empty() {
            bounded.push(ToolContent::Text { text: marker.clone() });
        }
        remaining = 0;
        marked = true;
    }
    if !marked && !marker.is_empty() {
        bounded.push(ToolContent::Text { text: marker });
    }
    let mut metadata = result.metadata.clone().unwrap_or_default();
    metadata.insert("truncated".into(), Value::Bool(true));
    if failure.is_none() {
        metadata.insert("outputPath".into(), Value::String(file.to_string_lossy().into_owned()));
    }
    metadata.insert(
        crate::tool::OUTPUT_BOUND_METADATA.into(),
        serde_json::to_value(crate::tool::OutputBound::bounded(
            "tool_output",
            failure.is_none().then(|| file.clone()),
        ))
        .unwrap_or(Value::Null),
    );
    ToolResult { output: result.output, content: bounded, metadata: Some(metadata) }
}

/// The longest preview whose marker still fits in `max_bytes`, or the preview alone when no marker can.
///
/// The marker is part of what the model receives, so it is reserved before the cut instead of appended
/// after it. When even an empty preview leaves no room for the marker, the preview is kept without it
/// (the metadata still names the saved output).
fn bounded_cut(text: &str, max_lines: usize, max_bytes: usize, total_lines: usize, saved: &str) -> (usize, String) {
    let line_end = after_lines(text, max_lines);
    let mut budget = max_bytes;
    for _ in 0..8 {
        let end = line_end.min(byte_boundary(text, budget));
        let shown_end = if text[..end].ends_with("\r\n") {
            end - 2
        } else if text[..end].ends_with('\n') {
            end - 1
        } else {
            end
        };
        let shown_lines = count_lines(&text[..end]);
        let rest = &text[shown_end..];
        let last_line_cut = shown_lines > 0 && shown_end < text.len() && !rest.starts_with('\n') && !rest.starts_with("\r\n");
        let range = if shown_lines == 0 { "0 lines".to_string() } else { format!("lines 1-{shown_lines}") };
        let marker = format!("[showing {range} of {total_lines}{}; {saved}]", if last_line_cut { " (last line cut)" } else { "" });
        // One more byte joins the marker to the preview as a separate content part.
        let needed = shown_end + 1 + marker.len();
        if needed <= max_bytes {
            return (shown_end, marker);
        }
        let over = needed - max_bytes;
        if budget <= over {
            break;
        }
        budget -= over;
    }
    let end = line_end.min(byte_boundary(text, max_bytes));
    let shown_end = if text[..end].ends_with("\r\n") {
        end - 2
    } else if text[..end].ends_with('\n') {
        end - 1
    } else {
        end
    };
    (shown_end, String::new())
}

/// How many lines `text` has, not counting an empty one after a final line break.
fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let breaks = text.matches('\n').count();
    1 + breaks - usize::from(text.ends_with('\n'))
}

/// Where the line after the first `count` lines starts, or the end of `text`.
fn after_lines(text: &str, count: usize) -> usize {
    let mut index = 0;
    for _ in 0..count {
        match text[index..].find('\n') {
            None => return text.len(),
            Some(next) => index += next + 1,
        }
    }
    index
}

/// The longest start of `text` that fits in `budget` UTF-8 bytes without splitting a character, emoji included.
fn byte_boundary(text: &str, budget: usize) -> usize {
    if budget >= text.len() {
        return text.len();
    }
    let mut index = budget;
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    if index == 0 {
        return 0;
    }
    let bytes = text.as_bytes();
    let (before, after) = (bytes[index - 1], bytes[index]);
    // Two ASCII characters always have a boundary between them, except the two halves of \r\n.
    if before < 0x80 && after < 0x80 {
        return if before == b'\r' && after == b'\n' { index - 1 } else { index };
    }
    // Otherwise back off to the start of the grapheme the cut is in. A line break always ends one, so segmenting from
    // the start of the line keeps flag pairs and long emoji sequences exact; one code point past the cut gives the
    // context.
    use unicode_segmentation::UnicodeSegmentation;
    let start = text[..index].rfind('\n').map_or(0, |i| i + 1);
    let next = text[index..].chars().next().map_or(0, char::len_utf8);
    let mut cluster = index;
    for (offset, _) in text[start..index + next].grapheme_indices(true) {
        if start + offset > index {
            break;
        }
        cluster = start + offset;
    }
    cluster
}

/// Node's text for a failed `fs` call: `<CODE>: <description>, <syscall> '<path>'`.
fn node_error(error: &std::io::Error, syscall: &str, path: &Path) -> String {
    #[cfg(unix)]
    let known = match error.raw_os_error() {
        Some(libc::EEXIST) => Some(("EEXIST", "file already exists")),
        Some(libc::ENOTDIR) => Some(("ENOTDIR", "not a directory")),
        Some(libc::ENOENT) => Some(("ENOENT", "no such file or directory")),
        Some(libc::EACCES) => Some(("EACCES", "permission denied")),
        Some(libc::EPERM) => Some(("EPERM", "operation not permitted")),
        Some(libc::ENOSPC) => Some(("ENOSPC", "no space left on device")),
        Some(libc::EDQUOT) => Some(("EDQUOT", "disk quota exceeded")),
        Some(libc::EROFS) => Some(("EROFS", "read-only file system")),
        Some(libc::EISDIR) => Some(("EISDIR", "illegal operation on a directory")),
        Some(libc::ENAMETOOLONG) => Some(("ENAMETOOLONG", "name too long")),
        Some(libc::EMFILE) => Some(("EMFILE", "too many open files")),
        _ => None,
    };
    #[cfg(not(unix))]
    let known: Option<(&str, &str)> = None;
    let (code, description) = known.unwrap_or(match error.kind() {
        std::io::ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        std::io::ErrorKind::PermissionDenied => ("EPERM", "operation not permitted"),
        std::io::ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        _ => ("EIO", "i/o error"),
    });
    format!("{code}: {description}, {syscall} '{}'", path.display())
}

/// `FileRetention.cleanup` over files matching `pattern`.
pub fn retention_cleanup(files: &[PathBuf], retention: Duration) {
    let Some(cutoff) = std::time::SystemTime::now().checked_sub(retention) else { return };
    for file in files {
        let Ok(meta) = std::fs::metadata(file) else { continue };
        let Ok(mtime) = meta.modified() else { continue };
        if mtime >= cutoff {
            continue;
        }
        let _ = std::fs::remove_file(file);
    }
}

/// Hourly cleanup body: delete `tool_[0-9a-f]{12}*` files older than 7 days.
pub fn cleanup(data: &Path) {
    let dir = directory(data);
    let re = regex::Regex::new(r"^tool_[0-9a-f]{12}").unwrap();
    let files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| re.is_match(&e.file_name().to_string_lossy()))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    retention_cleanup(&files, RETENTION);
}

/// Spawn the hourly cleanup loop (runs immediately, then every hour).
pub fn spawn_cleanup(data: PathBuf) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let dir = data.clone();
            let _ = tokio::task::spawn_blocking(move || cleanup(&dir)).await;
            tokio::time::sleep(Duration::from_secs(60 * 60)).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::{meta, OutputBound};

    fn text(t: &str) -> ToolContent {
        ToolContent::Text { text: t.to_string() }
    }

    fn texts(parts: &[&str]) -> ToolResult {
        ToolResult { output: None, content: parts.iter().map(|t| text(t)).collect(), metadata: None }
    }

    fn marker(result: &ToolResult) -> String {
        match result.content.last() {
            Some(ToolContent::Text { text }) => text.clone(),
            other => panic!("no marker: {other:?}"),
        }
    }

    fn path_of(result: &ToolResult) -> String {
        result.metadata.as_ref().unwrap().get("outputPath").unwrap().as_str().unwrap().to_string()
    }

    #[test]
    fn writes_oversized_text_and_returns_a_bounded_preview() {
        let dir = tempfile::tempdir().unwrap();
        let output = serde_json::json!({ "items": [1, 2, 3] });
        let input = ToolResult { output: Some(output.clone()), ..ToolResult::text("one\ntwo\nthree") };
        let result = truncate(input, 2, 1_000, dir.path());
        assert_eq!(result.output, Some(output));
        let path = path_of(&result);
        assert_eq!(result.metadata.as_ref().unwrap().get("truncated"), Some(&Value::Bool(true)));
        assert!(Path::new(&path).file_name().unwrap().to_string_lossy().starts_with("tool_"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\nthree");
        assert_eq!(
            result.content,
            vec![text("one\ntwo"), text(&format!("[showing lines 1-2 of 3; full output saved to {path}]"))]
        );
    }

    #[test]
    fn keeps_the_preview_when_the_full_output_cannot_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(DIRECTORY), "not a directory").unwrap();
        let result = truncate(ToolResult::text("one\ntwo\nthree"), 2, 1_000, dir.path());
        let metadata = result.metadata.as_ref().unwrap();
        assert_eq!(metadata.get("truncated"), Some(&Value::Bool(true)));
        // The bound is recorded, and no path is claimed when the save failed.
        assert!(metadata.get("outputBound").is_some());
        assert!(metadata.get("outputPath").is_none());
        assert_eq!(result.content[0], text("one\ntwo"));
        let re = regex::Regex::new(r"^\[showing lines 1-2 of 3; full output could not be saved: E[A-Z]+: [^\n]+\]$").unwrap();
        assert!(re.is_match(&marker(&result)), "{}", marker(&result));
        assert_eq!(
            marker(&result),
            format!(
                "[showing lines 1-2 of 3; full output could not be saved: EEXIST: file already exists, mkdir '{}']",
                dir.path().join(DIRECTORY).display()
            )
        );
    }

    #[test]
    fn cuts_at_the_byte_limit_inside_a_line_when_it_falls_there() {
        let dir = tempfile::tempdir().unwrap();
        let result = truncate(ToolResult::text("one\ntwo"), 100, 5, dir.path());
        // Five bytes leave no room for the marker: the preview stays and the metadata names the saved output.
        assert_eq!(result.content, vec![text("one\nt")]);
        assert!(result.metadata.as_ref().unwrap().get("outputPath").is_some());
    }

    #[test]
    fn shows_the_start_of_a_single_line_longer_than_the_byte_limit() {
        let dir = tempfile::tempdir().unwrap();
        let line = serde_json::json!({ "items": (0..50).collect::<Vec<_>>() }).to_string();
        let result = truncate(ToolResult::text(line.clone()), 100, 20, dir.path());
        // Twenty bytes leave no room for the marker: the preview is the start of the line.
        assert_eq!(result.content, vec![text(&line[..20])]);
        assert!(result.metadata.as_ref().unwrap().get("outputPath").is_some());
    }

    #[test]
    fn never_splits_a_character_or_an_emoji_at_the_cut() {
        let dir = tempfile::tempdir().unwrap();
        let family = "👨‍👩‍👧‍👦";
        let cases = [
            ("ab✓✓✓".to_string(), "ab✓"),
            (format!("ab{family}cd"), "ab"),
            ("ab👍🏽cd".to_string(), "ab"),
            ("ab🇯🇵cd".to_string(), "ab"),
            ("ab𝒳𝒳".to_string(), "ab𝒳"),
        ];
        for (input, shown) in cases {
            let result = truncate(ToolResult::text(input), 100, 7, dir.path());
            assert_eq!(result.content[0], text(shown));
        }
    }

    #[test]
    fn keeps_flags_and_long_clusters_whole_however_long_the_text_before_them() {
        use unicode_segmentation::UnicodeSegmentation;
        let dir = tempfile::tempdir().unwrap();
        let flags = truncate(ToolResult::text(format!("a{}", "🇯🇵".repeat(40))), 100, 165, dir.path());
        let shown = match &flags.content[0] {
            ToolContent::Text { text } => text.clone(),
            other => panic!("{other:?}"),
        };
        let after = shown.strip_prefix('a').expect("keeps the leading a");
        assert!(!after.is_empty(), "some flags fit");
        assert!(after.graphemes(true).all(|g| g == "🇯🇵"), "whole flag graphemes only: {shown:?}");
        // The marker is inside the cap too, which is what shrinks the preview.
        assert!(flags.text_content().len() <= 165, "{}", flags.text_content().len());
        let cluster = format!("👍{}", "🏽\u{0301}".repeat(60));
        let long = truncate(ToolResult::text(format!("ab{cluster}z")), 100, 165, dir.path());
        let shown = match &long.content[0] {
            ToolContent::Text { text } => text.clone(),
            other => panic!("{other:?}"),
        };
        let after = shown.strip_prefix("ab").expect("keeps the leading ab");
        assert!(after.graphemes(true).all(|g| g == "👍🏽\u{0301}"), "whole clusters only: {shown:?}");
    }

    #[test]
    fn cuts_inside_a_later_text_part_and_leaves_out_the_parts_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let inside = truncate(texts(&["", "abc", "defgh", ""]), 100, 6, dir.path());
        // Six bytes leave no room for the marker: the parts are cut and the rest is omitted.
        assert_eq!(inside.content, [text(""), text("abc"), text("de")]);
        assert!(inside.metadata.as_ref().unwrap().get("outputPath").is_some());
        let between = truncate(texts(&["abcde", "fgh"]), 100, 6, dir.path());
        assert_eq!(between.content, [text("abcde")]);
    }

    #[test]
    fn ends_a_line_cut_before_its_line_break() {
        let dir = tempfile::tempdir().unwrap();
        let crlf = truncate(ToolResult::text("one\r\ntwo\r\nthree"), 1, 1_000, dir.path());
        assert_eq!(crlf.content[0], text("one"));
        assert_eq!(crlf.content.len(), 2);
        assert!(marker(&crlf).starts_with("[showing lines 1-1 of 3;"));
        let blank = truncate(ToolResult::text("\nfoo\nbar"), 1, 1_000, dir.path());
        assert_eq!(blank.content.len(), 1);
        assert!(marker(&blank).starts_with("[showing lines 1-1 of 3;"));
    }

    #[test]
    fn counts_a_blank_last_line_of_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let result = truncate(ToolResult::text("a\n\n\nb"), 2, 1_000, dir.path());
        assert_eq!(result.content[0], text("a\n"));
        assert!(marker(&result).starts_with("[showing lines 1-2 of 4;"));
    }

    #[test]
    fn shows_nothing_under_a_zero_line_limit() {
        let dir = tempfile::tempdir().unwrap();
        let result = truncate(ToolResult::text("secret"), 0, 1_000, dir.path());
        assert_eq!(result.content.len(), 1);
        assert!(marker(&result).starts_with("[showing 0 lines of 1;"));
    }

    #[test]
    fn joins_text_parts_with_a_line_break_only_where_one_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let result = truncate(texts(&["one\n", "two", "three"]), 2, 1_000, dir.path());
        assert_eq!(std::fs::read_to_string(path_of(&result)).unwrap(), "one\ntwo\nthree");
        assert_eq!(&result.content[..2], &[text("one\n"), text("two")]);
        assert_eq!(result.content.len(), 3);
        assert!(marker(&result).starts_with("[showing lines 1-2 of 3;"));
    }

    #[test]
    fn preserves_mixed_content_ordering() {
        let dir = tempfile::tempdir().unwrap();
        let file = ToolContent::File { uri: "file:///image.png".into(), mime: "image/png".into(), name: None };
        let input = ToolResult { output: None, content: vec![text("before"), file.clone(), text("after\nomitted")], metadata: None };
        let result = truncate(input, 2, 1_000, dir.path());
        assert_eq!(&result.content[..3], &[text("before"), file, text("after")]);
        assert!(marker(&result).starts_with("[showing lines 1-2 of 3; full output saved to "));
    }

    #[test]
    fn skips_results_that_report_a_truncation_state() {
        let dir = tempfile::tempdir().unwrap();
        for state in [true, false] {
            let input = ToolResult::text("one\ntwo")
                .with_metadata(meta(vec![("truncated", Value::Bool(state)), ("source", Value::String("tool".into()))]));
            assert_eq!(truncate(input.clone(), 2_000, 51_200, dir.path()), input);
        }
    }

    #[test]
    fn marks_results_that_fit_without_changing_their_content() {
        let dir = tempfile::tempdir().unwrap();
        let result = truncate(ToolResult::text("small"), MAX_LINES, MAX_BYTES, dir.path());
        assert_eq!(result.metadata, Some(meta(vec![("truncated", Value::Bool(false))])));
        assert_eq!(result.content, vec![text("small")]);
    }

    #[test]
    fn does_not_count_a_trailing_newline_as_another_line() {
        let dir = tempfile::tempdir().unwrap();
        let result = truncate(ToolResult::text("one\ntwo\n"), 2, 1_000, dir.path());
        assert_eq!(result.metadata, Some(meta(vec![("truncated", Value::Bool(false))])));
        assert_eq!(result.content, vec![text("one\ntwo\n")]);
    }

    #[test]
    fn reports_a_trailing_newline_omitted_by_the_byte_limit() {
        let dir = tempfile::tempdir().unwrap();
        let result = truncate(ToolResult::text("one\n"), 2, 3, dir.path());
        // Three bytes leave no room for the marker.
        assert_eq!(result.content, [text("one")]);
        assert!(result.metadata.as_ref().unwrap().get("outputPath").is_some());
    }

    #[test]
    fn cleanup_removes_old_files() {
        let dir = tempfile::tempdir().unwrap();
        let out = directory(dir.path());
        std::fs::create_dir_all(&out).unwrap();
        let old = out.join("tool_0123456789abXYZ");
        let other = out.join("keep.txt");
        std::fs::write(&old, "x").unwrap();
        std::fs::write(&other, "x").unwrap();
        let past = std::time::SystemTime::now() - Duration::from_secs(8 * 24 * 3600);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(past).unwrap();
        std::fs::File::options().write(true).open(&other).unwrap().set_modified(past).unwrap();
        cleanup(dir.path());
        assert!(!old.exists());
        assert!(other.exists());
    }

    fn config_with(bytes: Option<usize>) -> crate::tool::ToolConfig {
        crate::tool::ToolConfig { tool_output_grep_max_bytes: bytes, ..Default::default() }
    }

    #[test]
    fn the_search_cap_defaults_to_50_kib_and_zero_is_the_rollback() {
        assert_eq!(search_max_bytes(&config_with(None)), MAX_BYTES);
        assert_eq!(search_max_bytes(&config_with(Some(1_234))), 1_234);
        assert!(search_cap_disabled(&config_with(Some(0))));
        assert!(!search_cap_disabled(&config_with(None)));
    }

    #[test]
    fn a_small_result_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let small = "Found 1 match\n/a.txt:\n  Line 1: x";
        let out = bound_text(small, MAX_BYTES, dir.path());
        assert!(!out.bounded);
        assert_eq!(out.text, small);
        assert!(out.output_path.is_none());
        assert_eq!(out.omitted_bytes, 0);
    }

    #[test]
    fn a_result_exactly_at_the_limit_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let full = "x".repeat(100);
        let out = bound_text(&full, 100, dir.path());
        assert!(!out.bounded);
        assert_eq!(out.text.len(), 100);
    }

    #[test]
    fn a_bounded_result_stays_within_the_limit_and_saves_everything() {
        let dir = tempfile::tempdir().unwrap();
        let full: String = (0..500).map(|i| format!("line {i} {}\n", "y".repeat(20))).collect();
        let out = bound_text(&full, 512, dir.path());
        assert!(out.bounded);
        assert!(out.text.len() <= 512, "{}", out.text.len());
        assert!(out.text.contains("Output truncated to 512 bytes"), "{}", out.text);
        let saved = std::fs::read_to_string(out.output_path.as_ref().unwrap()).unwrap();
        assert_eq!(saved, full, "nothing is lost, only paged");
        assert!(out.omitted_bytes > 0);
    }

    #[test]
    fn a_multibyte_cut_keeps_whole_characters() {
        let dir = tempfile::tempdir().unwrap();
        let full = "é".repeat(1_000);
        let out = bound_text(&full, 401, dir.path());
        assert!(out.bounded);
        assert!(out.text.len() <= 401, "{}", out.text.len());
        assert!(!out.text.contains('\u{FFFD}'), "a split character would show a replacement");
        assert!(out.text.starts_with('é'));
    }

    #[test]
    fn a_zero_cap_is_the_legacy_passthrough() {
        let dir = tempfile::tempdir().unwrap();
        let full = "z".repeat(10_000);
        let out = bound_text(&full, 0, dir.path());
        assert!(!out.bounded);
        assert_eq!(out.text, full);
        assert!(out.output_path.is_none());
    }

    #[test]
    fn a_declared_bound_is_exempt_but_a_bare_truncated_key_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let long = "line\n".repeat(1_000);
        // A tool that only claims truncation in metadata is still bounded by the generic path.
        let claimed = ToolResult::text(long.clone()).with_metadata(meta(vec![("truncated", Value::Bool(false))]));
        let bounded = truncate(claimed, 10, 100, dir.path());
        assert_eq!(bounded.metadata.as_ref().unwrap()["truncated"], Value::Bool(true));
        assert!(bounded.text_content().len() <= 100, "{}", bounded.text_content().len());
        // A tool that declares a bound is left alone.
        let declared = ToolResult::text(long).with_bound(OutputBound::bounded("test", None));
        assert_eq!(truncate(declared.clone(), 10, 100, dir.path()), declared);
        assert_eq!(declared.bound(), OutputBound::bounded("test", None));
    }

    #[test]
    fn the_legacy_presence_check_is_still_selectable() {
        let dir = tempfile::tempdir().unwrap();
        let claimed = ToolResult::text("line\n".repeat(1_000)).with_metadata(meta(vec![("truncated", Value::Bool(false))]));
        let untouched = truncate_with(claimed.clone(), 10, 100, dir.path(), true);
        assert_eq!(untouched, claimed, "the old check exempts any result carrying the key");
    }

    #[test]
    fn the_marker_is_counted_inside_the_byte_budget() {
        let dir = tempfile::tempdir().unwrap();
        let text: String = (0..200).map(|i| format!("row {i} {}\n", "z".repeat(30))).collect();
        for max in [64, 128, 512, 1_024] {
            let result = truncate(ToolResult::text(text.clone()), 10_000, max, dir.path());
            let shown = result.text_content();
            assert!(shown.len() <= max, "max {max}: {} bytes", shown.len());
            if max >= 512 {
                assert!(shown.contains("[showing"), "max {max}: {shown}");
            }
        }
    }

    #[test]
    fn a_nested_value_over_the_cap_is_bounded_and_the_full_text_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut budget = NestedBudget::new();
        let bounded = budget.bound(Value::String("n".repeat(1_000)), 100, dir.path());
        let text = bounded.as_str().unwrap();
        assert!(text.len() <= 100, "{}", text.len());
        assert!(text.contains("Output truncated"), "{text}");
        assert!(budget.remaining() < NESTED_AGGREGATE_BYTES);
    }

    #[test]
    fn the_aggregate_cap_stops_later_nested_values() {
        let dir = tempfile::tempdir().unwrap();
        let mut budget = NestedBudget::with_limit(50);
        let small = budget.bound(Value::String("a".repeat(40)), 1_000, dir.path());
        assert_eq!(small, Value::String("a".repeat(40)));
        assert_eq!(budget.remaining(), 10);
        let next = budget.bound(Value::String("b".repeat(40)), 1_000, dir.path());
        assert!(next.as_str().unwrap().len() <= 10, "{next}");
        let exhausted = budget.bound(Value::String("c".into()), 1_000, dir.path());
        assert!(exhausted.as_str().unwrap().contains("budget exhausted"), "{exhausted}");
    }

    #[test]
    fn a_small_nested_value_is_passed_through() {
        let dir = tempfile::tempdir().unwrap();
        let mut budget = NestedBudget::new();
        assert_eq!(budget.bound(Value::String("small".into()), 1_000, dir.path()), Value::String("small".into()));
        assert_eq!(budget.remaining(), NESTED_AGGREGATE_BYTES - 5);
    }

    /// The HO-05 byte measurements, printed with `--nocapture`.
    #[test]
    fn measured_byte_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            ("small", "Found 1 match\n/a.txt:\n  Line 1: x".to_string(), MAX_BYTES),
            ("exactly-at-limit", "x".repeat(100), 100),
            ("oversized", (0..500).map(|i| format!("line {i} {}\n", "y".repeat(20))).collect::<String>(), 512),
            ("multibyte", "é".repeat(1_000), 401),
        ];
        for (name, full, cap) in cases {
            let out = bound_text(&full, cap, dir.path());
            eprintln!("HO-05 {name}: full={} cap={cap} returned={} bounded={} omitted={}", full.len(), out.text.len(), out.bounded, out.omitted_bytes);
            assert!(out.text.len() <= cap, "{name}");
        }
    }
}

/// A minimal host and context for tool unit tests that need to execute a tool.
#[cfg(test)]
pub(crate) mod test_support {
    use std::path::Path;
    use std::sync::Arc;

    use async_trait::async_trait;

    use crate::host::{PermissionError, PermissionRequest, ToolHost};
    use crate::tool::{ToolConfig, ToolContext};

    struct Allow;

    #[async_trait]
    impl ToolHost for Allow {
        async fn ask_permission(&self, _request: PermissionRequest) -> Result<(), PermissionError> {
            Ok(())
        }
    }

    pub(crate) fn context(dir: &Path, config: ToolConfig) -> ToolContext {
        let mut global = rally_util::Global::resolve();
        global.data = dir.join(".data");
        global.bin = dir.join(".bin");
        global.home = dir.join(".home");
        ToolContext {
            session_id: "ses_test".into(),
            message_id: "msg_test".into(),
            call_id: "call_1".into(),
            agent: "build".into(),
            directory: dir.to_path_buf(),
            worktree: dir.to_path_buf(),
            project_id: "prj".into(),
            workspace_id: None,
            global: Arc::new(global),
            cancel: tokio_util::sync::CancellationToken::new(),
            stop: Default::default(),
            progress: Arc::new(|_| {}),
            config: Arc::new(config),
            host: Arc::new(Allow),
        }
    }
}
