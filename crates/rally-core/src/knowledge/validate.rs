//! The vault validator (HO-41 acceptance criteria).
//!
//! `validate` is read-only. It walks the configured scope, parses each Markdown
//! note's frontmatter, and returns every finding with the file and the line that
//! caused it. Acceptance is stated in terms of this report:
//!
//! - it passes (no `Finding` above `warn` in severity, or no finding at all with
//!   [`Level`] `strict`) on a fixture vault and on the real vault on demand;
//! - no file is moved, renamed or deleted — the walk only reads;
//! - a note outside the scope is invisible: the walk never leaves the scope's jail
//!   and never follows a symlink;
//! - findings name a file line, so a human edits the vault, not rust.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::knowledge::frontmatter::{parse, Document, Value};
use crate::knowledge::note::{Date, Freshness, Note, NoteType, Status};
use crate::knowledge::vault::{is_within, VaultScope};

/// Severity of one finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// A note the validator could not read at all.
    Info,
    /// Valid everywhere but a schema drift worth seeing once.
    Warn,
    /// The note breaks the declared schema.
    Error,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }
}

/// One finding, addressed to a file and (when the file could be read) a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    /// Scope-relative path, so a report never contains a machine path.
    pub file: String,
    /// 1-based line, or 0 when the problem is the file as a whole.
    pub line: usize,
    /// A stable machine-readable code (`missing-project`, `bad-date`, …).
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            write!(f, "{}: {} [{}]", self.file, self.message, self.code)
        } else {
            write!(f, "{}:{}: {} [{}]", self.file, self.line, self.message, self.code)
        }
    }
}

/// What the validator does and does not check.
#[derive(Debug, Clone)]
pub struct Rules {
    /// The project id every typed knowledge note must declare.
    pub project: String,
    /// The reference date for freshness; the caller passes "today".
    pub today: Date,
    /// Age (days) after which a typed note is reported stale.
    pub stale_after_days: i64,
    /// Also report vault files that carry no schema frontmatter at all.
    pub report_untyped: bool,
    /// Folders that are the vault's own machinery and are not notes to validate.
    pub skip_dirs: Vec<String>,
}

impl Rules {
    pub fn new(project: impl Into<String>, today: Date) -> Self {
        Self {
            project: project.into(),
            today,
            stale_after_days: 180,
            report_untyped: false,
            skip_dirs: vec![".obsidian".into(), ".trash".into(), ".git".into(), "node_modules".into()],
        }
    }
}

/// The whole report: findings plus the notes that validated.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub scope: Option<PathBuf>,
    pub findings: Vec<Finding>,
    pub notes: Vec<NoteRow>,
    pub files: usize,
}

/// One validated note, in walk order.
#[derive(Debug, Clone)]
pub struct NoteRow {
    pub path: String,
    pub project: Option<String>,
    pub note_type: Option<NoteType>,
    pub status: Option<Status>,
    pub freshness: Freshness,
}

impl Report {
    /// No `Error` findings.
    pub fn ok(&self) -> bool {
        !self.findings.iter().any(|f| f.level == Level::Error)
    }

    pub fn errors(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| f.level == Level::Error)
    }

    pub fn count(&self, level: Level) -> usize {
        self.findings.iter().filter(|f| f.level == level).count()
    }

    /// A human-readable report: one finding per line, then a summary.
    pub fn render(&self) -> String {
        let mut out = String::new();
        for finding in &self.findings {
            out.push_str(&finding.to_string());
            out.push('\n');
        }
        out.push_str(&format!(
            "{} files, {} notes, {} error(s), {} warning(s), {} informational\n",
            self.files,
            self.notes.len(),
            self.count(Level::Error),
            self.count(Level::Warn),
            self.count(Level::Info)
        ));
        out
    }
}

/// A markdown file the walk considered.
struct Candidate {
    path: PathBuf,
    relative: String,
}

/// Walk `scope.directory` without leaving it. Symlinks are skipped, not followed, so a
/// link planted in the vault cannot pull in a note (or a vault) outside the jail.
fn walk(scope: &VaultScope, rules: &Rules) -> (Vec<Candidate>, Vec<Finding>) {
    let mut files = Vec::new();
    let mut findings = Vec::new();
    let mut stack = vec![scope.directory.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            findings.push(Finding {
                level: Level::Info,
                file: relative(&scope.directory, &dir),
                line: 0,
                code: "unreadable-directory",
                message: "the directory could not be read".into(),
            });
            continue;
        };
        let mut items: Vec<_> = entries.flatten().collect();
        items.sort_by_key(|e| e.file_name());
        for entry in items {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_symlink() {
                findings.push(Finding {
                    level: Level::Warn,
                    file: relative(&scope.directory, &path),
                    line: 0,
                    code: "symlink",
                    message: "symlinks are skipped: the validator never follows one".into(),
                });
                continue;
            }
            if meta.is_dir() {
                if rules.skip_dirs.iter().any(|s| s == &name) {
                    continue;
                }
                if !is_within(&scope.directory, &path) {
                    continue;
                }
                stack.push(path);
            } else if meta.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md")) {
                files.push(Candidate { relative: relative(&scope.directory, &path), path });
            }
        }
    }
    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    (files, findings)
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// Validate every note in the scope. Never writes, never moves, never deletes.
pub fn validate(scope: &VaultScope, rules: &Rules) -> Report {
    let (files, mut findings) = walk(scope, rules);
    let mut notes = Vec::new();
    for candidate in &files {
        let text = match std::fs::read_to_string(&candidate.path) {
            Ok(text) => text,
            Err(_) => {
                findings.push(Finding {
                    level: Level::Info,
                    file: candidate.relative.clone(),
                    line: 0,
                    code: "unreadable",
                    message: "the note is not valid UTF-8 text".into(),
                });
                continue;
            }
        };
        let document = match parse(&text) {
            Ok(document) => document,
            Err(error) => {
                findings.push(Finding {
                    level: Level::Error,
                    file: candidate.relative.clone(),
                    line: error.line,
                    code: "frontmatter",
                    message: error.message,
                });
                continue;
            }
        };
        let note = Note::from_document(&candidate.relative, &document);
        let freshness = note.freshness(rules.today, rules.stale_after_days);
        check(&candidate.relative, &document, &note, freshness.clone(), rules, &mut findings);
        notes.push(NoteRow {
            path: candidate.relative.clone(),
            project: note.project.clone(),
            note_type: note.note_type.clone(),
            status: note.status,
            freshness,
        });
    }
    Report { scope: Some(scope.directory.clone()), findings, notes, files: files.len() }
}

/// The per-note rules. Each finding carries the line of the property it blames, falling
/// back to the frontmatter's first line for a missing key.
fn check(
    file: &str,
    document: &Document,
    note: &Note,
    freshness: Freshness,
    rules: &Rules,
    findings: &mut Vec<Finding>,
) {
    // A missing key is blamed on the frontmatter's first line: there is no line to
    // point at, and pointing at another key's line would mislead the reader.
    let first = document.keys().next().map(|(_, l)| l).unwrap_or(2);
    let typing = match &note.note_type {
        Some(NoteType::Unknown(raw)) => {
            findings.push(Finding {
                level: Level::Error,
                file: file.to_string(),
                line: document.line_of("type").unwrap_or(first),
                code: "unknown-type",
                message: format!("unknown note type {raw:?}; known types are decision, runbook, index, work-log, template, wiki, project"),
            });
            note.note_type.clone()
        }
        other => other.clone(),
    };

    if !note.declared_type {
        if rules.report_untyped {
            findings.push(Finding {
                level: Level::Info,
                file: file.to_string(),
                line: first,
                code: "untyped",
                message: "no `type` property: the note stays valid, it is just not knowledge".into(),
            });
        }
        check_dates(file, document, note, findings);
        return;
    }

    let requires = typing.as_ref().is_some_and(NoteType::requires_properties);
    if requires {
        if note.project.is_none() {
            findings.push(Finding {
                level: Level::Error,
                file: file.to_string(),
                line: first,
                code: "missing-project",
                message: format!("a {} note must declare `project`", typing.as_ref().unwrap().as_str()),
            });
        }
        if note.source.is_none() {
            findings.push(Finding {
                level: Level::Error,
                file: file.to_string(),
                line: document.line_of("type").unwrap_or(first),
                code: "missing-source",
                message: "a knowledge note must declare `source` (where it came from)".into(),
            });
        }
    }
    if let Some(project) = &note.project
        && project != &rules.project
    {
        findings.push(Finding {
            level: Level::Error,
            file: file.to_string(),
            line: document.line_of("project").unwrap_or(first),
            code: "project-mismatch",
            message: format!("`project: {project}` is outside this scope (expected {})", rules.project),
        });
    }
    if document.get("status").is_some() && note.status.is_none() {
        findings.push(Finding {
            level: Level::Error,
            file: file.to_string(),
            line: document.line_of("status").unwrap_or(first),
            code: "bad-status",
            message: "`status` must be draft, active, superseded or archived".into(),
        });
    }
    for tag in &note.tags {
        if tag != &tag.to_ascii_lowercase() || tag.chars().any(|c| c.is_whitespace()) || tag.is_empty() {
            findings.push(Finding {
                level: Level::Warn,
                file: file.to_string(),
                line: document.line_of("tags").unwrap_or(first),
                code: "bad-tag",
                message: format!("tag {tag:?} should be a lower-case slug without spaces"),
            });
        }
    }
    check_dates(file, document, note, findings);
    if let Freshness::Stale { days, stale_after_days } = freshness {
        findings.push(Finding {
            level: Level::Warn,
            file: file.to_string(),
            line: document.line_of("updated").or_else(|| document.line_of("created")).unwrap_or(first),
            code: "stale",
            message: format!("last updated {days} days ago (stale after {stale_after_days})"),
        });
    }
    check_location(file, note, findings);
}

/// `created`, `updated` and every `observations[*].at` must be real dates.
fn check_dates(file: &str, document: &Document, note: &Note, findings: &mut Vec<Finding>) {
    for key in ["created", "updated"] {
        if let Some(raw) = document.get(key).and_then(Value::as_str) {
            if Date::parse(raw).is_none() {
                findings.push(Finding {
                    level: Level::Error,
                    file: file.to_string(),
                    line: document.line_of(key).unwrap_or(1),
                    code: "bad-date",
                    message: format!("`{key}: {raw:?}` is not a YYYY-MM-DD date"),
                });
            }
        } else if document.get(key).is_some() {
            findings.push(Finding {
                level: Level::Error,
                file: file.to_string(),
                line: document.line_of(key).unwrap_or(1),
                code: "bad-date",
                message: format!("`{key}` must be a single date"),
            });
        }
    }
    if let Some(value) = document.get("observations") {
        if value.items().is_empty() {
            findings.push(Finding {
                level: Level::Error,
                file: file.to_string(),
                line: document.line_of("observations").unwrap_or(1),
                code: "bad-observation",
                message: "`observations` must be a list of `- at: <date>` items".into(),
            });
        } else if note.observations.len() != value.items().len() {
            findings.push(Finding {
                level: Level::Error,
                file: file.to_string(),
                line: document.line_of("observations").unwrap_or(1),
                code: "bad-observation",
                message: format!(
                    "{} observation(s) have no valid `at` date",
                    value.items().len() - note.observations.len()
                ),
            });
        }
    }
}


/// Where a typed note lives is a soft convention, not a schema rule (the vault keeps
/// its own layout, so the validator only warns if an obvious kind is far from home).
fn check_location(file: &str, note: &Note, findings: &mut Vec<Finding>) {
    let Some(kind) = &note.note_type else { return };
    let expected: &[&str] = match kind {
        NoteType::Decision => &["decisions/", "decision/", "adr/"],
        NoteType::WorkLog => &["logs/", "work-logs/", "journal/"],
        NoteType::Template => &["templates/", "_templates/"],
        _ => return,
    };
    if expected.iter().any(|prefix| file.contains(prefix)) {
        return;
    }
    findings.push(Finding {
        level: Level::Warn,
        file: file.to_string(),
        line: 0,
        code: "misplaced",
        message: format!(
            "a {} note usually lives under {}",
            kind.as_str(),
            expected.join(" or ")
        ),
    });
}

/// Which files are part of the schema, for the "nothing moved" proof in tests: the set
/// of paths and their modification times, before and after a validation run.
pub fn snapshot(root: &Path) -> BTreeSet<(String, Option<std::time::SystemTime>)> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.is_dir() {
                stack.push(path);
            } else {
                out.insert((relative(root, &path), meta.modified().ok()));
            }
        }
    }
    out
}
