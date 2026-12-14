//! A deliberately small YAML-subset reader for note frontmatter, with line numbers.
//!
//! It exists so validation can say "file, line" without depending on a full YAML
//! library (and without rally ever writing YAML). Supported:
//!
//! - `key: value` scalars, quoted or bare;
//! - `key:` followed by an indented block that is either
//!   - a list (`- item`), or
//!   - a list of maps (`- at: …` / `  source: …`), or
//!   - a plain string (folded onto one line);
//! - `tags: [a, b]` flow lists of simple scalars;
//! - `#` comments, blank lines, and unknown keys (kept, never rejected).
//!
//! Everything else (anchors, multi-document streams, tags, block scalars) is a
//! [`FrontmatterError`] with its line. That is intentional: a note using those is
//! outside the schema's supported subset and a human should look at it.
//!
//! Line numbers are 1-based and absolute in the file, so a finding points at the line
//! the reader would edit, not at an offset inside the frontmatter.

use std::collections::BTreeMap;

/// A schema-relevant parse problem, always addressed to a file line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmatterError {
    pub line: usize,
    pub message: String,
}

impl FrontmatterError {
    fn new(line: usize, message: impl Into<String>) -> Self {
        Self { line, message: message.into() }
    }
}

/// One frontmatter value, flattened into what the schema needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// A scalar, already unquoted.
    Scalar(String),
    /// A list of scalars (flow lists included).
    List(Vec<String>),
    /// A list of maps (observations). Stored as ordered key → scalar pairs.
    Maps(Vec<BTreeMap<String, String>>),
}

impl Value {
    /// The scalar, or `None` for a list.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Scalar(s) => Some(s),
            _ => None,
        }
    }

    /// A list of scalars; a scalar is treated as one space-separated entry per token
    /// (the `tags: a b c` shorthand), and maps contribute nothing.
    pub fn strings(&self) -> Vec<String> {
        match self {
            Value::Scalar(s) => s.split_whitespace().map(str::to_string).collect(),
            Value::List(items) => items.clone(),
            Value::Maps(_) => vec![],
        }
    }

    /// Map entries (empty for anything but `Maps`).
    pub fn items(&self) -> &[BTreeMap<String, String>] {
        match self {
            Value::Maps(items) => items,
            _ => &[],
        }
    }
}

/// A parsed frontmatter document: insertion-ordered keys with their line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    present: bool,
    entries: Vec<(String, Value, usize)>,
}

impl Document {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn present(&self) -> bool {
        self.present
    }

    /// Look up a key (case-sensitive, as written in the note).
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|(k, _, _)| k == key).map(|(_, v, _)| v)
    }

    /// The line a key was written on, for findings.
    pub fn line_of(&self, key: &str) -> Option<usize> {
        self.entries.iter().find(|(k, _, _)| k == key).map(|(_, _, line)| *line)
    }

    /// Every key, in file order.
    pub fn keys(&self) -> impl Iterator<Item = (&str, usize)> {
        self.entries.iter().map(|(k, _, line)| (k.as_str(), *line))
    }
}

/// Split the opening `---` block off a markdown document. Returns the frontmatter
/// body and the [start, end] line range (inclusive) it occupies in the file.
fn block(text: &str) -> Option<(Vec<&str>, usize, usize)> {
    let mut lines = text.lines();
    let first = lines.next()?;
    if first.trim() != "---" {
        return None;
    }
    let mut body = Vec::new();
    for (index, line) in lines.enumerate() {
        let number = index + 2;
        if line.trim() == "---" {
            return Some((body, 2, number));
        }
        body.push(line);
    }
    // An opening fence with no closing fence: the whole file is frontmatter-shaped.
    Some((body, 2, text.lines().count().max(2)))
}

fn unquote(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        return v[1..v.len() - 1].to_string();
    }
    v.to_string()
}

fn strip_comment(value: &str) -> &str {
    let mut out = value;
    let mut quote: Option<char> = None;
    for (i, c) in value.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '#' && (i == 0 || value[..i].ends_with(' ')) => {
                out = &value[..i];
                break;
            }
            None => {}
        }
    }
    out.trim()
}

/// A flow list `[a, b, "c d"]`.
fn flow_list(value: &str) -> Option<Vec<String>> {
    let v = value.trim();
    let inner = v.strip_prefix('[')?.strip_suffix(']')?;
    if inner.trim().is_empty() {
        return Some(vec![]);
    }
    Some(inner.split(',').map(|part| unquote(part.trim())).collect())
}

/// `key: value` → (key, raw value).
fn split_key(line: &str) -> Option<(String, String)> {
    let (key, value) = line.split_once(':')?;
    let key = key.trim();
    if key.is_empty() || key.contains(' ') || key.starts_with('-') {
        return None;
    }
    Some((key.to_string(), value.to_string()))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Parse one document's frontmatter.
pub fn parse(text: &str) -> Result<Document, FrontmatterError> {
    let Some((body, start, _end)) = block(text) else {
        return Ok(Document::empty());
    };
    let mut entries: Vec<(String, Value, usize)> = Vec::new();
    let mut index = 0;
    while index < body.len() {
        let raw = body[index];
        let number = start + index;
        let line = strip_comment(raw);
        if line.trim().is_empty() {
            index += 1;
            continue;
        }
        if indent(raw) > 0 {
            return Err(FrontmatterError::new(number, "unexpected indented line outside a block"));
        }
        let Some((key, rest)) = split_key(line) else {
            return Err(FrontmatterError::new(number, format!("expected `key: value`, found {:?}", line.trim())));
        };
        let value = strip_comment(&rest).trim().to_string();
        index += 1;
        if !value.is_empty() {
            let parsed = match flow_list(&value) {
                Some(items) => Value::List(items),
                None => Value::Scalar(unquote(&value)),
            };
            entries.push((key, parsed, number));
            continue;
        }
        // A block: collect the indented lines that follow.
        let mut block_lines: Vec<(usize, &str)> = Vec::new();
        while index < body.len() {
            let candidate = body[index];
            if candidate.trim().is_empty() {
                break;
            }
            if indent(candidate) == 0 {
                break;
            }
            block_lines.push((start + index, candidate));
            index += 1;
        }
        if block_lines.is_empty() {
            entries.push((key, Value::Scalar(String::new()), number));
            continue;
        }
        // A list begins with a `-` item; continuation keys under a map item are
        // indented deeper than the dash and are part of that item.
        let is_list = block_lines
            .first()
            .is_some_and(|(_, l)| l.trim_start().starts_with("- ") || l.trim() == "-");
        if !is_list {
            let folded = block_lines
                .iter()
                .map(|(_, l)| l.trim())
                .collect::<Vec<_>>()
                .join(" ");
            entries.push((key, Value::Scalar(folded), number));
            continue;
        }
        // `- scalar` or `- k: v` (a map item: its later keys are indented deeper than
        // the item's own `-`; a line at the dash's indent starts a new item).
        let mut scalars = Vec::new();
        let mut maps: Vec<BTreeMap<String, String>> = Vec::new();
        let mut current: Option<(usize, BTreeMap<String, String>)> = None;
        let mut saw_map = false;
        for (line_no, item) in &block_lines {
            let raw_indent = indent(item);
            let trimmed = item.trim_start();
            if let Some(rest) = trimmed.strip_prefix('-') {
                let rest = rest.trim();
                if let Some((k, v)) = split_key(rest) {
                    saw_map = true;
                    if let Some((_, done)) = current.take() {
                        maps.push(done);
                    }
                    let mut map = BTreeMap::new();
                    map.insert(k, unquote(strip_comment(&v)));
                    current = Some((raw_indent, map));
                } else {
                    if current.is_some() {
                        return Err(FrontmatterError::new(*line_no, "a scalar item after a map item"));
                    }
                    scalars.push(unquote(rest));
                }
            } else if let Some((k, v)) = split_key(trimmed) {
                match current.as_mut() {
                    // A continuation key is indented deeper than its item's dash.
                    Some((dash_indent, map)) if raw_indent > *dash_indent => {
                        map.insert(k, unquote(strip_comment(&v)));
                    }
                    _ => return Err(FrontmatterError::new(*line_no, "a map entry without a `- ` item")),
                }
            } else {
                return Err(FrontmatterError::new(*line_no, format!("unexpected list line {:?}", trimmed)));
            }
        }
        if let Some((_, done)) = current.take() {
            maps.push(done);
        }
        if saw_map || !maps.is_empty() {
            entries.push((key, Value::Maps(maps), number));
        } else {
            entries.push((key, Value::List(scalars), number));
        }
    }
    Ok(Document { present: true, entries })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_fence_means_no_frontmatter() {
        let doc = parse("# Just a note\n\nBody.\n").unwrap();
        assert!(!doc.present());
        assert!(doc.get("type").is_none());
    }

    #[test]
    fn scalars_lists_and_maps_keep_their_lines() {
        let text = "---\nproject: alpha\ntype: decision\ntags: [one, two]\nobservations:\n  - at: 2026-12-01\n    source: repo\naliases:\n  - x\n  - y\n---\n\nBody\n";
        let doc = parse(text).unwrap();
        assert_eq!(doc.line_of("project"), Some(2));
        assert_eq!(doc.get("project").unwrap().as_str(), Some("alpha"));
        assert_eq!(doc.get("tags").unwrap().strings(), vec!["one", "two"]);
        assert_eq!(doc.get("aliases").unwrap().strings(), vec!["x", "y"]);
        let items = doc.get("observations").unwrap().items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["source"], "repo");
    }

    #[test]
    fn comments_quotes_and_unknown_keys_are_kept_harmlessly() {
        let doc = parse("---\n# comment\ntype: 'runbook' # trailing\nunknown-key: kept\ntags: a b c\n---\n").unwrap();
        assert_eq!(doc.get("type").unwrap().as_str(), Some("runbook"));
        assert_eq!(doc.get("unknown-key").unwrap().as_str(), Some("kept"));
        assert_eq!(doc.get("tags").unwrap().strings(), vec!["a", "b", "c"]);
    }

    #[test]
    fn a_malformed_line_is_an_error_with_its_file_line() {
        let err = parse("---\nproject: alpha\nnot a pair\n---\n").unwrap_err();
        assert_eq!(err.line, 3);
        assert!(err.message.contains("key: value"), "{}", err.message);
    }
}
