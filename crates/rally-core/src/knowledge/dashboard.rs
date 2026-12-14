//! The knowledge dashboard: a **read-only projection** over the index and the review queue
//! (HO-42). It renders; it never writes and never reloads a note body.
//!
//! The shape mirrors the Factory Board ([`crate::knowledge::dashboard::Snapshot`] is a
//! value assembled from `kv` rows and a [`Review`]): per project it shows note counts,
//! stale entries, duplicates and other proposals, the last observation and its freshness,
//! and the freshness counts before/after the last consolidation review. Because the
//! snapshot is derived, deleting the index and refreshing restores it; deleting the
//! *dashboard* loses nothing at all.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::knowledge::consolidate::{self, Kind, Review};
use crate::knowledge::index::{self, IndexedNote, Manifest};
use crate::knowledge::Date;

/// Freshness counts for one scope, as a table row.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreshnessCounts {
    pub fresh: usize,
    pub stale: usize,
    pub unknown: usize,
}

impl FreshnessCounts {
    pub fn total(&self) -> usize {
        self.fresh + self.stale + self.unknown
    }
}

/// One project's dashboard block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectBlock {
    pub project: String,
    /// The vault directory name only (never its absolute path).
    pub vault: String,
    /// When the index last saw the scope (epoch ms).
    pub observed_at: u64,
    /// Days between the observation and the dashboard's reference date, when known.
    pub observed_days_ago: Option<u64>,
    pub notes: usize,
    pub freshness: FreshnessCounts,
    /// Notes with no `type`: the vault's own prose, counted but not "knowledge".
    pub untyped: usize,
    /// Validator findings from the last refresh.
    pub errors: usize,
    pub warnings: usize,
    /// Notes by declared type (`decision`, `wiki`, …), sorted.
    pub by_type: BTreeMap<String, usize>,
    /// The most common tags, highest first, at most ten.
    pub top_tags: Vec<(String, usize)>,
    /// Proposals this pass, by kind.
    pub proposals: BTreeMap<String, usize>,
    /// The kind of note most often duplicated, and how many copies: the "duplicates" line.
    pub duplicates: usize,
    /// A bound on duplicates shown; the first few (so a huge queue stays readable).
    pub stale_entries: Vec<String>,
}

/// The whole dashboard: one block per indexed scope, in project order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub projects: Vec<ProjectBlock>,
    /// The reference date the freshness columns were computed for.
    pub today: String,
    /// `true` when at least one index row exists. A missing index renders an empty
    /// dashboard, never an error: the dashboard is derived.
    pub indexed: bool,
}

impl Snapshot {
    pub fn totals(&self) -> FreshnessCounts {
        let mut out = FreshnessCounts::default();
        for block in &self.projects {
            out.fresh += block.freshness.fresh;
            out.stale += block.freshness.stale;
            out.unknown += block.freshness.unknown;
        }
        out
    }

    /// A compact table for the terminal: one row per project.
    pub fn render_table(&self) -> String {
        let mut out = String::from(
            "project        vault                notes  fresh  stale  unk  untyped  errors  warnings  proposals  observed\n",
        );
        for block in &self.projects {
            let proposals: usize = block.proposals.values().sum();
            let observed = block
                .observed_days_ago
                .map(|d| format!("{d}d ago"))
                .unwrap_or_else(|| "never".into());
            out.push_str(&format!(
                "{:<14} {:<20} {:>5}  {:>5}  {:>5}  {:>3}  {:>7}  {:>6}  {:>8}  {:>9}  {}\n",
                clip(&block.project, 14),
                clip(&block.vault, 20),
                block.notes,
                block.freshness.fresh,
                block.freshness.stale,
                block.freshness.unknown,
                block.untyped,
                block.errors,
                block.warnings,
                proposals,
                observed,
            ));
        }
        let total = self.totals();
        out.push_str(&format!(
            "\ntotal: {} note(s), {} fresh, {} stale, {} unknown — reference date {}\n",
            total.total(),
            total.fresh,
            total.stale,
            total.unknown,
            self.today
        ));
        out
    }
}

fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn observed_days_ago(observed_at: u64, today: Date) -> Option<u64> {
    // Epoch ms → civil date, without a timezone: UTC is the observation's own clock.
    let millis_per_day: u64 = 86_400_000;
    let days = (observed_at / millis_per_day) as i64;
    let (year, month, day) = civil_from_days(days)?;
    let observed = Date { year, month, day };
    Some((today.days() - observed.days()).max(0) as u64)
}

/// Howard Hinnant's `civil_from_days`, the inverse of `Date::days`.
fn civil_from_days(days: i64) -> Option<(i32, u32, u32)> {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    if !(0..=12).contains(&(m as u32)) {
        return None;
    }
    Some((year, m as u32, d as u32))
}

/// Assemble one project block from its indexed rows, its review queue and the reference date.
pub fn block(manifest: &Manifest, notes: &[IndexedNote], review: &Review, today: Date) -> ProjectBlock {
    let mut freshness = FreshnessCounts::default();
    let mut by_type: BTreeMap<String, usize> = BTreeMap::new();
    let mut tags: BTreeMap<String, usize> = BTreeMap::new();
    let mut stale_entries = Vec::new();
    for note in notes {
        match note.freshness.as_str() {
            "fresh" => freshness.fresh += 1,
            "stale" => {
                freshness.stale += 1;
                if stale_entries.len() < 5 {
                    stale_entries.push(note.path.clone());
                }
            }
            _ => freshness.unknown += 1,
        }
        if let Some(kind) = &note.note_type {
            *by_type.entry(kind.clone()).or_insert(0) += 1;
        }
        for tag in &note.tags {
            *tags.entry(tag.clone()).or_insert(0) += 1;
        }
    }
    let mut top_tags: Vec<(String, usize)> = tags.into_iter().collect();
    top_tags.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    top_tags.truncate(10);
    let mut proposals: BTreeMap<String, usize> = BTreeMap::new();
    for kind in [Kind::Retire, Kind::Merge, Kind::Split, Kind::Relink] {
        let n = review.count(kind);
        if n > 0 {
            proposals.insert(kind.as_str().to_string(), n);
        }
    }
    // "Duplicates" is the merge proposals' subject count, not their proposal count.
    let duplicates = review
        .proposals
        .iter()
        .filter(|p| p.kind == Kind::Merge)
        .map(|p| p.notes.len())
        .sum();
    ProjectBlock {
        project: manifest.project.clone(),
        vault: manifest.vault.clone(),
        observed_at: manifest.observed_at,
        observed_days_ago: observed_days_ago(manifest.observed_at, today),
        notes: notes.len(),
        freshness,
        untyped: notes.iter().filter(|n| n.note_type.is_none()).count(),
        errors: manifest.errors,
        warnings: manifest.warnings,
        by_type,
        top_tags,
        proposals,
        duplicates,
        stale_entries,
    }
}

/// The whole dashboard from `kv` rows only. Pure: no vault read, no write.
///
/// `reviews` are the consolidation reviews to merge in (the caller may have run them
/// separately, or pass none: the dashboard then shows freshness without proposals).
pub fn snapshot(manifests: &[Manifest], notes: &BTreeMap<String, Vec<IndexedNote>>, reviews: &BTreeMap<String, Review>, today: Date) -> Snapshot {
    let mut projects = Vec::new();
    for manifest in manifests {
        let empty = Vec::new();
        let rows = notes.get(&manifest.hash).unwrap_or(&empty);
        let empty_review = Review { project: manifest.project.clone(), proposals: vec![], considered: 0, today: String::new() };
        let review = reviews.get(&manifest.hash).unwrap_or(&empty_review);
        projects.push(block(manifest, rows, review, today));
    }
    projects.sort_by(|a, b| a.project.cmp(&b.project).then(a.vault.cmp(&b.vault)));
    Snapshot {
        indexed: !projects.is_empty(),
        projects,
        today: format!("{:04}-{:02}-{:02}", today.year, today.month, today.day),
    }
}

/// The dashboard over a live database: every indexed scope, plus an optional in-memory
/// review per scope. Reading is all it does; the `notes` and reviews are not stored here.
pub fn from_database(db: &rally_storage::Database, reviews: &BTreeMap<String, Review>, today: Date) -> anyhow::Result<Snapshot> {
    let manifests = index::manifests(db)?;
    let mut notes = BTreeMap::new();
    for manifest in &manifests {
        notes.insert(manifest.hash.clone(), index::notes(db, &manifest.hash)?);
    }
    Ok(snapshot(&manifests, &notes, reviews, today))
}

/// Freshness counts and proposal counts before and after a consolidation review, for the
/// benchmark method "proposed diffs plus freshness counts before/after". A proposal pass
/// changes nothing, so an honest "after" equals the "before" until a human edits: this
/// helper computes both from the same rows and returns the pair, which the test asserts
/// are equal. It is deliberately not a simulation of an accepted change.
pub fn freshness_before_after(notes: &[IndexedNote]) -> (FreshnessCounts, FreshnessCounts) {
    let mut counts = FreshnessCounts::default();
    for note in notes {
        match note.freshness.as_str() {
            "fresh" => counts.fresh += 1,
            "stale" => counts.stale += 1,
            _ => counts.unknown += 1,
        }
    }
    (counts.clone(), counts)
}

/// Proposals worth showing in a dashboard's detail pane, in a stable order.
pub fn propose_for_dashboard(review: &Review, limit: usize) -> Vec<consolidate::Proposal> {
    review.proposals.iter().take(limit).cloned().collect()
}

/// The type of a note as the dashboard labels it; `untyped` when the note declares none.
pub fn type_label(note: &IndexedNote) -> String {
    match note.note_type.as_deref() {
        Some(kind) => kind.to_string(),
        None => "untyped".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::consolidate::{Proposal, Review};
    use crate::knowledge::index::{Manifest, scope_hash};

    fn manifest(notes: usize, stale: usize) -> Manifest {
        Manifest {
            project: "alpha".into(),
            vault: "Work Vault".into(),
            hash: scope_hash("alpha", "Work Vault"),
            observed_at: 1_765_000_000_000,
            today: "2026-12-10".into(),
            stale_after_days: 180,
            notes,
            stale,
            untyped: 0,
            errors: 0,
            warnings: 0,
        }
    }

    fn note(path: &str, freshness: &str, kind: Option<&str>, tags: &[&str]) -> IndexedNote {
        IndexedNote {
            path: path.into(),
            project: Some("alpha".into()),
            note_type: kind.map(str::to_string),
            status: None,
            source: None,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            freshness: freshness.into(),
            age_days: None,
            hash: "sha256:0".into(),
            excerpt: String::new(),
            bytes: 0,
        }
    }

    fn review() -> Review {
        Review {
            project: "alpha".into(),
            proposals: vec![],
            considered: 0,
            today: "2026-12-10".into(),
        }
    }

    #[test]
    fn a_dashboard_block_counts_freshness_types_tags_and_proposals() {
        let notes = vec![
            note("a.md", "fresh", Some("decision"), &["notes"]),
            note("b.md", "fresh", Some("decision"), &["notes"]),
            note("c.md", "stale", Some("wiki"), &["stale"]),
            note("d.md", "unknown", None, &[]),
        ];
        let proposal = |kind: consolidate::Kind, notes: usize, id: &str| consolidate::Proposal {
            id: id.into(),
            kind,
            reason: "test".into(),
            notes: (0..notes).map(|i| format!("n{i}.md")).collect(),
            changes: vec![],
            requires_approval: true,
        };
        let review = Review {
            project: "alpha".into(),
            proposals: vec![proposal(consolidate::Kind::Merge, 2, "m"), proposal(consolidate::Kind::Retire, 1, "r")],
            considered: 4,
            today: "2026-12-10".into(),
        };
        let today = Date::parse("2026-12-10").unwrap();
        let block = block(&manifest(4, 1), &notes, &review, today);
        assert_eq!(block.freshness, FreshnessCounts { fresh: 2, stale: 1, unknown: 1 });
        assert_eq!(block.untyped, 1);
        assert_eq!(block.by_type["decision"], 2);
        assert_eq!(block.by_type["wiki"], 1);
        assert_eq!(block.top_tags.first().unwrap(), &("notes".to_string(), 2));
        assert_eq!(block.proposals["merge"], 1);
        assert_eq!(block.duplicates, 2);
    }

    #[test]
    fn the_dashboard_is_empty_not_broken_without_an_index() {
        let snapshot = snapshot(&[], &BTreeMap::new(), &BTreeMap::new(), Date::parse("2026-12-10").unwrap());
        assert!(!snapshot.indexed);
        assert!(snapshot.projects.is_empty());
        assert!(snapshot.render_table().contains("total: 0 note(s)"));
    }

    #[test]
    fn proposals_never_change_freshness() {
        let notes = vec![note("a.md", "fresh", Some("decision"), &[]), note("b.md", "stale", Some("wiki"), &[])];
        let (before, after) = freshness_before_after(&notes);
        assert_eq!(before, after);
        assert_eq!(before, FreshnessCounts { fresh: 1, stale: 1, unknown: 0 });
    }

    #[test]
    fn civil_days_round_trip() {
        for text in ["1970-01-01", "2000-02-29", "2026-12-10"] {
            let date = Date::parse(text).unwrap();
            assert_eq!(civil_from_days(date.days()), Some((date.year, date.month, date.day)), "{text}");
        }
    }
}
