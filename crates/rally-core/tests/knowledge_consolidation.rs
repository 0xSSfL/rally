//! HO-42: knowledge consolidation (reviewed proposals only) and the read-only dashboard.
//!
//! Everything here uses the synthetic vault under `tests/fixtures/knowledge-consolidation`
//! or a temporary copy. No test touches the real Work vault, and no API in the module under
//! test writes to a vault: the acceptance criterion "nothing is applied without approval"
//! is checked by comparing a byte-level snapshot of the vault before and after every pass.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rally_core::knowledge::{
    consolidate::{self, Kind},
    dashboard,
    index,
    validate::{self, Rules},
    vault::{self, VaultPolicy},
    Date,
};

fn consolidation_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/knowledge-consolidation")
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn copy() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Work Vault");
    copy_tree(&consolidation_fixture(), &root);
    (tmp, root)
}

fn scope(root: &Path) -> rally_core::knowledge::VaultScope {
    // The fixture has no project filtering; the scope is the vault root itself, confirmed.
    vault::resolve_scope(
        &root.display().to_string(),
        &[root.display().to_string()],
        Path::new("/"),
        &VaultPolicy { allow_root_after_confirmation: true, ..Default::default() },
    )
    .unwrap()
}

fn rules() -> Rules {
    let mut rules = Rules::new("alpha", Date::parse("2026-12-10").unwrap());
    rules.stale_after_days = 180;
    rules.report_untyped = false;
    rules
}

#[test]
fn the_pass_proposes_every_kind_and_applies_none() {
    let (_tmp, root) = copy();
    let before = validate::snapshot(&root);
    let (report, review) = rally_core::knowledge::review(&scope(&root), &rules());
    let after = validate::snapshot(&root);
    assert_eq!(before, after, "a consolidation pass must not touch the vault");

    let kinds: Vec<Kind> = review.proposals.iter().map(|p| p.kind).collect();
    assert!(kinds.contains(&Kind::Retire), "{kinds:?}");
    assert!(kinds.contains(&Kind::Merge), "{kinds:?}");
    assert!(kinds.contains(&Kind::Split), "{kinds:?}");
    assert!(kinds.contains(&Kind::Relink), "{kinds:?}");
    assert!(review.proposals.iter().all(|p| p.requires_approval));

    let retire = review.proposals.iter().find(|p| p.kind == Kind::Retire).unwrap();
    assert_eq!(retire.notes, ["decisions/0002-superseded.md"], "only the superseded note retires");

    let merge = review.proposals.iter().find(|p| p.kind == Kind::Merge).unwrap();
    assert_eq!(merge.notes, ["decisions/0001-grow-faster.md", "decisions/0003-grow-faster.md"]);

    let split = review.proposals.iter().find(|p| p.kind == Kind::Split).unwrap();
    assert_eq!(split.notes, ["wiki/long.md"]);

    let relink: Vec<_> = review.proposals.iter().filter(|p| p.kind == Kind::Relink).collect();
    assert!(relink.iter().any(|p| p.reason.contains("does not exist")), "{relink:?}");
    assert!(relink.iter().any(|p| p.notes.contains(&"Projects/alpha/index.md".to_string())));

    // Every proposal renders as a diff that says what it changes and why.
    let rendered = review.render();
    for proposal in &review.proposals {
        assert!(rendered.contains(&proposal.id));
        assert!(rendered.contains("reason:"));
        assert!(!proposal.diff().is_empty());
    }
    assert!(rendered.contains("Nothing was applied."));
    let _ = report;
    let _ = kinds;
}

#[test]
fn a_rejected_proposal_changes_nothing() {
    let (_tmp, root) = copy();
    let before = validate::snapshot(&root);
    let (_, review) = rally_core::knowledge::review(&scope(&root), &rules());
    // "Reject" every proposal: drop them and re-run. A proposal is a value, so there is
    // nothing to undo; the vault must be identical either way.
    let rejected: Vec<_> = review.proposals.iter().filter(|p| p.requires_approval).collect();
    assert!(!rejected.is_empty());
    let after = validate::snapshot(&root);
    assert_eq!(before, after, "rejecting proposals must leave the vault byte-identical");
    let again = rally_core::knowledge::review(&scope(&root), &rules());
    assert_eq!(again.1.proposals, review.proposals, "a rerun proposes the same review");
}

#[test]
fn a_proposal_diff_names_the_file_and_line_it_would_change() {
    let (_tmp, root) = copy();
    let (_, review) = rally_core::knowledge::review(&scope(&root), &rules());
    let relink = review.proposals.iter().find(|p| p.kind == Kind::Relink && p.reason.contains("does not exist")).unwrap();
    let change = &relink.changes[0];
    let consolidate::Change::Rewrite { path, line, before, after } = change else {
        panic!("expected a rewrite, got {change:?}");
    };
    assert_eq!(path, "Projects/alpha/index.md");
    assert!(line.is_some());
    assert!(before.contains(".."), "{before:?}");
    assert_eq!(before, after, "a missing target has no new path: the proposal asks a human");
    let diff = relink.diff();
    assert!(diff.contains("@@ Projects/alpha/index.md:"), "{diff}");
}

#[test]
fn the_index_is_derived_rebuildable_and_loses_no_knowledge() {
    let (tmp, root) = copy();
    let data = tmp.path().join("rally-data");
    let db = rally_storage::Database::open(&data.join("rally.db"), &data).unwrap();
    let scope = scope(&root);
    let first = index::refresh(&db, &scope, &rules(), 1_765_000_000_000).unwrap();
    assert!(first.notes >= 5, "{:?}", first);
    let rows = index::notes(&db, &first.hash).unwrap();
    assert_eq!(rows.len(), first.notes);
    assert!(rows.iter().all(|r| r.hash.starts_with("sha256:")), "{rows:?}");
    // No absolute path and no note body leaks into the cache.
    let dump = serde_json::to_string(&rows).unwrap();
    assert!(!dump.contains(root.to_str().unwrap()), "the index must not store a machine path");
    // The excerpt is the first body line; the rest of a note is not in the cache.
    // The excerpt is the first body line of `wiki/long.md`; no later line of the note is stored.
    assert!(dump.contains("One thing."), "the excerpt is kept for the dashboard: {dump}");
    assert!(!dump.contains("Another thing."), "the index stores an excerpt, not the body");
    let other = rows.iter().find(|r| r.path == "decisions/0002-superseded.md").unwrap();
    assert_eq!(other.excerpt, "Superseded by 0001.", "the excerpt is the first body line");

    // Deleting every knowledge: row and refreshing restores exactly the same rows.
    let removed = index::forget(&db, &first.hash).unwrap();
    assert!(removed > 0);
    assert!(index::notes(&db, &first.hash).unwrap().is_empty());
    assert!(index::manifest(&db, &first.hash).unwrap().is_none());
    let second = index::rebuild(&db, &scope, &rules(), 1_765_000_000_000).unwrap();
    assert_eq!(second, first);
    assert_eq!(index::notes(&db, &first.hash).unwrap(), rows);

    // The index never writes outside its prefix.
    let others = db.kv_scan_all("", 1_000, 10_000).unwrap();
    assert!(others.iter().all(|(key, _)| key.starts_with("knowledge:")), "{:?}", others.iter().map(|(k, _)| k).take(3).collect::<Vec<_>>());
}

#[test]
fn the_dashboard_is_a_read_only_projection_over_the_index() {
    let (tmp, root) = copy();
    let data = tmp.path().join("rally-data");
    let db = rally_storage::Database::open(&data.join("rally.db"), &data).unwrap();
    let scope = scope(&root);
    let manifest = index::refresh(&db, &scope, &rules(), 1_765_000_000_000).unwrap();
    let (_, review) = rally_core::knowledge::review(&scope, &rules());
    let mut reviews = BTreeMap::new();
    reviews.insert(manifest.hash.clone(), review);

    let today = Date::parse("2026-12-10").unwrap();
    let before = validate::snapshot(&root);
    let snapshot = dashboard::from_database(&db, &reviews, today).unwrap();
    let after = validate::snapshot(&root);
    assert_eq!(before, after, "the dashboard must not touch the vault");

    assert!(snapshot.indexed);
    assert_eq!(snapshot.projects.len(), 1);
    let block = &snapshot.projects[0];
    assert_eq!(block.project, "alpha");
    assert_eq!(block.notes, manifest.notes);
    assert!(block.duplicates >= 2, "the duplicate decision pair is reported: {block:?}");
    assert!(block.proposals.contains_key("merge"));
    assert!(block.freshness.stale >= 1, "the stale wiki page is counted");

    let table = snapshot.render_table();
    assert!(table.contains("alpha"), "{table}");
    assert!(!table.contains(root.to_str().unwrap()), "no machine path in the dashboard");

    // Derived: an empty database renders an empty dashboard, not an error.
    let empty_root = tempfile::tempdir().unwrap();
    let empty = rally_storage::Database::open(&empty_root.path().join("rally.db"), &empty_root.path().join("data")).unwrap();
    let snapshot = dashboard::from_database(&empty, &BTreeMap::new(), today).unwrap();
    assert!(!snapshot.indexed);
    assert!(snapshot.projects.is_empty());
}

#[test]
fn freshness_before_equals_freshness_after_a_review() {
    let (tmp, root) = copy();
    let data = tmp.path().join("rally-data");
    let db = rally_storage::Database::open(&data.join("rally.db"), &data).unwrap();
    let scope = scope(&root);
    let manifest = index::refresh(&db, &scope, &rules(), 1_765_000_000_000).unwrap();
    let rows = index::notes(&db, &manifest.hash).unwrap();
    let (before, after) = dashboard::freshness_before_after(&rows);
    assert_eq!(before, after, "proposals change no freshness until a human edits");
    assert!(before.total() > 0);
}

#[test]
fn nested_markdown_links_resolve_inside_the_scope_only() {
    let (_tmp, root) = copy();
    let (_, review) = rally_core::knowledge::review(&scope(&root), &rules());
    // Nothing the pass emits names a path outside the vault.
    for proposal in &review.proposals {
        for change in &proposal.changes {
            let path = match change {
                consolidate::Change::Remove { path, .. } | consolidate::Change::Add { path, .. } | consolidate::Change::Rewrite { path, .. } => path,
            };
            assert!(!path.starts_with('/'), "{path}");
            assert!(!path.contains(".."), "{path}");
        }
    }
    assert_eq!(consolidate::resolve_link("docs/a.md", "../../../escape.md"), "escape.md");
}

/// End to end: one validation, one refresh, one review, one dashboard — the order a CLI or
/// the server would use. The vault is read once and never touched.
#[test]
fn the_pipeline_validates_refreshes_reviews_and_renders_without_touching_the_vault() {
    let (tmp, root) = copy();
    let scope = scope(&root);
    let rules = rules();
    let before = validate::snapshot(&root);

    // rally.db lives in rally's own data dir, never inside the vault.
    let data = tmp.path().join("rally-data");
    let db = rally_storage::Database::open(&data.join("rally.db"), &data).unwrap();
    let manifest = index::refresh(&db, &scope, &rules, 1_765_000_000_000).unwrap();
    let (report, review) = rally_core::knowledge::review(&scope, &rules);
    assert_eq!(report.notes.len(), manifest.notes, "the index covers what was validated");
    assert!(!review.proposals.is_empty());

    let mut reviews = BTreeMap::new();
    reviews.insert(manifest.hash.clone(), review.clone());
    let snapshot = dashboard::from_database(&db, &reviews, Date::parse("2026-12-10").unwrap()).unwrap();
    assert_eq!(snapshot.totals().total(), manifest.notes);
    assert!(snapshot.render_table().contains(&format!("total: {} note(s)", manifest.notes)));

    let again = validate::snapshot(&root);
    assert_eq!(before, again, "the pipeline is read-only over the vault");
}
