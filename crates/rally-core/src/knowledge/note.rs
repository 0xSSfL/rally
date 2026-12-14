//! The note schema (HO-41): the structured properties rally reads out of a Work-vault
//! note's YAML frontmatter.
//!
//! The schema **adds** keys; it never claims the frontmatter for itself. A note with
//! no frontmatter at all is a perfectly valid note (the vault's own prose files,
//! indexes and logs are often like that), so validation reports it only where a
//! type requires properties — not merely because the keys are missing. Unknown keys,
//! comments, ordering and duplicate-free content are all preserved: this module has
//! no writer. The properties are:
//!
//! | Property | Required | Meaning |
//! |---|---|---|
//! | `project` | yes for knowledge types | the rally project id this note belongs to; must equal the scope's project |
//! | `type` | yes for knowledge types | [`NoteType`]: one of the known kinds |
//! | `status` | no | [`Status`]: `draft`, `active`, `superseded`, `archived` |
//! | `source` | no | provenance: where the knowledge came from (a path, a URL, a session) |
//! | `created` | no | `YYYY-MM-DD` or an RFC 3339 timestamp |
//! | `updated` | no | same format; the freshness clock starts here |
//! | `tags` | no | a list of lower-case slugs, or a single space-separated string |
//! | `observations` | no | a list of `{at: <timestamp>, source: <text>}` read observations |
//!
//! Freshness is **derived**, never stored twice: the newest of `updated` and the
//! observations decides the status ([`Note::freshness`]).

use std::path::Path;

pub use crate::knowledge::frontmatter::{parse, Document, FrontmatterError};

/// One known note kind. Anything else is `unknown:<value>` and reported, never guessed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteType {
    /// A decision record; expected at `decisions/`.
    Decision,
    /// A runbook or procedure; expected at `procedures/` or `docs/`.
    Runbook,
    /// A project or repository index; expected at the vault's index locations.
    Index,
    /// A dated work log; expected under a `logs/` or `work-logs/` folder.
    WorkLog,
    /// A note template that other notes are copied from.
    Template,
    /// A wiki/docs page that is not typed more specifically.
    Wiki,
    /// A project note that is none of the above.
    Project,
    /// Any other non-empty string, kept verbatim after the prefix.
    Unknown(String),
}

impl NoteType {
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "decision" | "adr" => NoteType::Decision,
            "runbook" | "procedure" => NoteType::Runbook,
            "index" | "hub" => NoteType::Index,
            "work-log" | "worklog" | "log" | "journal-entry" => NoteType::WorkLog,
            "template" => NoteType::Template,
            "wiki" | "doc" | "docs" => NoteType::Wiki,
            "project" | "note" => NoteType::Project,
            other => NoteType::Unknown(other.to_string()),
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            NoteType::Decision => "decision".into(),
            NoteType::Runbook => "runbook".into(),
            NoteType::Index => "index".into(),
            NoteType::WorkLog => "work-log".into(),
            NoteType::Template => "template".into(),
            NoteType::Wiki => "wiki".into(),
            NoteType::Project => "project".into(),
            NoteType::Unknown(other) => format!("unknown:{other}"),
        }
    }

    /// Whether the schema requires `project`, `type` and `source` for this kind.
    ///
    /// Indexes and work logs are the vault's own working documents; the schema adds
    /// properties to them where present but does not demand them (that is the
    /// "adds, never replaces" rule).
    pub fn requires_properties(&self) -> bool {
        matches!(self, NoteType::Decision | NoteType::Runbook | NoteType::Project | NoteType::Wiki)
    }
}

/// Lifecycle status. Absent means `active` (the vault's default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Draft,
    Active,
    Superseded,
    Archived,
}

impl Status {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "draft" => Some(Status::Draft),
            "active" | "current" | "published" => Some(Status::Active),
            "superseded" | "obsolete" | "replaced" => Some(Status::Superseded),
            "archived" | "retired" => Some(Status::Archived),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Draft => "draft",
            Status::Active => "active",
            Status::Superseded => "superseded",
            Status::Archived => "archived",
        }
    }
}

/// A parsed calendar date, no timezone, no clock dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl Date {
    /// Days since the civil epoch (Howard Hinnant's `days_from_civil`), for ordering
    /// and age arithmetic without pulling in a date crate.
    pub fn days(self) -> i64 {
        let (y, m, d) = (self.year as i64, self.month as i64, self.day as i64);
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    /// Parse `YYYY-MM-DD`, or the date part of an RFC 3339 timestamp.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let date = text.get(..10)?;
        let mut parts = date.split('-');
        let year: i32 = parts.next()?.parse().ok()?;
        let month: u32 = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        // Reject a day the month cannot hold (Feb 31, Apr 31), so a typo is a date
        // error and not a silently clamped one.
        const DAYS: [u32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let longest = if month == 2 && leap { 29 } else { DAYS[(month - 1) as usize] };
        if day > longest {
            return None;
        }
        // `YYYY-MM-DD` alone, or followed by `T`/a space and a time (RFC 3339-ish).
        let rest = &text[10..];
        if !rest.is_empty() && !(rest.starts_with('T') || rest.starts_with(' ') || rest.starts_with('t')) {
            return None;
        }
        Some(Date { year, month, day })
    }
}

/// One read observation: when the note's content was observed at `source`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observation {
    pub at: Date,
    /// Where the content came from; may be empty when the note does not say.
    pub source: String,
}

/// A note read from the vault. Every field is what the file says; nothing is inferred
/// except `freshness`, which is a pure function of the file's own timestamps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub path: String,
    pub project: Option<String>,
    pub note_type: Option<NoteType>,
    pub status: Option<Status>,
    pub source: Option<String>,
    pub created: Option<Date>,
    pub updated: Option<Date>,
    pub tags: Vec<String>,
    pub observations: Vec<Observation>,
    /// `true` when the file had frontmatter (even empty).
    pub has_frontmatter: bool,
    /// `false` for the vault's own untyped notes: allowed, just not knowledge.
    pub declared_type: bool,
}

/// How old a note is relative to a reference date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Freshness {
    /// The note carries no date at all; freshness is unknown, not "fresh".
    Unknown,
    /// Newer than the stale horizon.
    Fresh { days: i64 },
    /// At or past the stale horizon (a derived state, never a stored one).
    Stale { days: i64, stale_after_days: i64 },
}

impl Note {
    /// The newest date the note itself records (`updated`, else the last observation,
    /// else `created`).
    pub fn newest_date(&self) -> Option<Date> {
        self.updated.max(self.observations.iter().map(|o| o.at).max()).max(self.created)
    }

    /// Freshness against `today`, with `stale_after_days` as the horizon.
    pub fn freshness(&self, today: Date, stale_after_days: i64) -> Freshness {
        match self.newest_date() {
            None => Freshness::Unknown,
            Some(date) => {
                // A future date (a hand typo, a clock skew) is never "stale": report it
                // as fresh with a non-negative age rather than a negative one.
                let days = (today.days() - date.days()).max(0);
                if days >= stale_after_days {
                    Freshness::Stale { days, stale_after_days }
                } else {
                    Freshness::Fresh { days }
                }
            }
        }
    }

    /// Read one note's properties from its already-parsed frontmatter, leaving the
    /// body to the caller. Unknown keys are ignored here (they stay in the file).
    pub fn from_document(path: &str, document: &Document) -> Note {
        let get = |key: &str| document.get(key).and_then(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let project = get("project");
        let note_type = get("type").map(|t| NoteType::parse(&t));
        let status = get("status").and_then(|s| Status::parse(&s));
        let source = get("source");
        let created = get("created").and_then(|s| Date::parse(&s));
        let updated = get("updated").and_then(|s| Date::parse(&s));
        let tags = document.get("tags").map(|v| v.strings()).unwrap_or_default();
        let observations = document
            .get("observations")
            .map(|v| {
                v.items()
                    .iter()
                    .filter_map(|item| {
                        let at = item.get("at").and_then(|s| Date::parse(s))?;
                        Some(Observation { at, source: item.get("source").cloned().unwrap_or_default() })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Note {
            path: path.to_string(),
            declared_type: note_type.is_some(),
            project,
            note_type,
            status,
            source,
            created,
            updated,
            tags,
            observations,
            has_frontmatter: document.present(),
        }
    }

    /// Read one markdown file, returning its note and any frontmatter parse error.
    /// A file with no frontmatter yields a note with `has_frontmatter == false`.
    pub fn read(path: &Path) -> std::io::Result<(Note, Option<FrontmatterError>)> {
        let text = std::fs::read_to_string(path)?;
        let display = path.to_string_lossy().into_owned();
        match parse(&text) {
            Ok(document) => Ok((Note::from_document(&display, &document), None)),
            Err(error) => Ok((Note::from_document(&display, &Document::empty()), Some(error))),
        }
    }

    /// The index row for the read-only dashboard projection: what a list shows before
    /// any body is loaded.
    pub fn summary(&self) -> NoteSummary {
        NoteSummary {
            path: self.path.clone(),
            project: self.project.clone(),
            note_type: self.note_type.as_ref().map(NoteType::as_str),
            status: self.status.map(Status::as_str).map(str::to_string),
            tags: self.tags.clone(),
            newest: self.newest_date(),
        }
    }
}

/// One row of the read-only knowledge index (a projection, never a store).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteSummary {
    pub path: String,
    pub project: Option<String>,
    pub note_type: Option<String>,
    pub status: Option<String>,
    pub tags: Vec<String>,
    pub newest: Option<Date>,
}
