//! HO-41: the Work-vault knowledge schema, project mapping and validator.
//!
//! Every test works on the synthetic vault under `tests/fixtures/knowledge-vault` or
//! on a copy of it in a temporary directory. Nothing here reads the real Work vault,
//! and the module under test has no write path.

use std::path::{Path, PathBuf};

use rally_core::knowledge::{
    validate::{self, Level, Rules},
    vault::{self, ProjectMap, ScopeError, VaultPolicy},
    Date, Freshness, Note, NoteType,
};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/knowledge-vault")
}

/// Copy the fixture vault into a temp dir so a test may add symlinks or files.
fn copy() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Work Vault");
    copy_tree(&fixture(), &root);
    (tmp, root)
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

fn scope(root: &Path) -> rally_core::knowledge::VaultScope {
    vault::resolve_scope(&root.display().to_string(), &[root.display().to_string()], Path::new("/"), &VaultPolicy { allow_root_after_confirmation: true, ..Default::default() })
        .unwrap()
}

fn rules() -> Rules {
    let mut rules = Rules::new("alpha", Date::parse("2026-12-10").unwrap());
    rules.report_untyped = true;
    rules
}

#[test]
fn the_validator_passes_the_good_notes_of_the_fixture_vault() {
    let root = fixture();
    let report = validate::validate(&scope(&root), &rules());
    // One intentionally invalid note (`Projects/alpha/invalid.md`); the vault's own
    // `AGENTS.md`/`REPOS.md` carry a valid `index` type after all, so every error
    // names that file and nothing else.
    let offenders: std::collections::BTreeSet<&str> = report.errors().map(|f| f.file.as_str()).collect();
    assert_eq!(offenders, ["Projects/alpha/invalid.md"].into_iter().collect(), "{}", report.render());
    assert!(!report.render().contains('\u{0}'));
}

#[test]
fn every_error_names_a_file_and_a_line() {
    let root = fixture();
    let report = validate::validate(&scope(&root), &rules());
    let errors: Vec<_> = report.errors().collect();
    assert!(!errors.is_empty());
    for finding in &errors {
        assert!(finding.line > 0, "{finding}");
        assert!(finding.file.ends_with(".md"), "{finding}");
        // Scope-relative, so a report never leaks a machine path.
        assert!(!finding.file.starts_with('/'), "{finding}");
        assert!(!finding.to_string().contains(root.to_str().unwrap()), "{finding}");
    }
    let codes: Vec<_> = errors.iter().map(|f| f.code).collect();
    for expected in ["unknown-type", "project-mismatch", "bad-status", "bad-date"] {
        assert!(codes.contains(&expected), "missing {expected} in {codes:?}");
    }
    // A bad tag is a warning: the note is still readable and findable.
    let tag = report.findings.iter().find(|f| f.code == "bad-tag").expect("bad-tag");
    assert_eq!(tag.level, Level::Warn);
    let bad_date = errors.iter().find(|f| f.code == "bad-date").unwrap();
    assert_eq!(bad_date.file, "Projects/alpha/invalid.md");
    assert_eq!(bad_date.line, 7, "the `created` line: {}", bad_date);
}

#[test]
fn a_typed_note_missing_its_project_is_an_error_on_the_frontmatter() {
    let (_tmp, root) = copy();
    std::fs::write(
        root.join("decisions/broken.md"),
        "---\ntype: decision\nsource: fixture\n---\n\n# no project\n",
    )
    .unwrap();
    let report = validate::validate(&scope(&root), &rules());
    let finding = report
        .errors()
        .find(|f| f.file == "decisions/broken.md" && f.code == "missing-project")
        .expect("missing-project");
    assert_eq!(finding.line, 2, "blamed on the first frontmatter line: {finding}");
    assert!(!finding.to_string().contains(":1:"), "{finding}");
}

#[test]
fn an_untyped_note_stays_valid_and_is_reported_as_information() {
    let (_tmp, root) = copy();
    std::fs::write(root.join("scratch.md"), "# A scratch note\n\nNo frontmatter at all.\n").unwrap();
    let report = validate::validate(&scope(&root), &rules());
    assert!(report.findings.iter().filter(|f| f.code == "untyped").all(|f| f.level == Level::Info));
    let finding = report.findings.iter().find(|f| f.file == "scratch.md").expect("untyped finding");
    assert_eq!(finding.level, Level::Info);
    assert_eq!(finding.code, "untyped");

    let mut quiet = rules();
    quiet.report_untyped = false;
    let report = validate::validate(&scope(&root), &quiet);
    assert!(!report.findings.iter().any(|f| f.file == "scratch.md"));
}

#[test]
fn a_stale_note_is_a_warning_not_an_error() {
    let root = fixture();
    let report = validate::validate(&scope(&root), &rules());
    let row = report.notes.iter().find(|n| n.path == "decisions/old-2019.md").expect("old note");
    match &row.freshness {
        Freshness::Stale { days, stale_after_days } => {
            assert!(*days > 2000, "{days}");
            assert_eq!(*stale_after_days, 180);
        }
        other => panic!("expected stale, got {other:?}"),
    }
    let finding = report.findings.iter().find(|f| f.file == "decisions/old-2019.md").expect("stale finding");
    assert_eq!(finding.level, Level::Warn);
    assert_eq!(finding.code, "stale");

    // With a horizon beyond the note's age it is fresh again.
    let mut lenient = rules();
    lenient.stale_after_days = 10_000;
    let report = validate::validate(&scope(&root), &lenient);
    assert!(!report.findings.iter().any(|f| f.file == "decisions/old-2019.md"));
}

#[test]
fn freshness_uses_the_newest_of_updated_and_observations() {
    let note = Note {
        path: "n.md".into(),
        project: Some("alpha".into()),
        note_type: Some(NoteType::Decision),
        status: None,
        source: Some("fixture".into()),
        created: Some(Date::parse("2026-01-01").unwrap()),
        updated: Some(Date::parse("2026-03-01").unwrap()),
        tags: vec![],
        observations: vec![rally_core::knowledge::Observation {
            at: Date::parse("2026-06-01").unwrap(),
            source: "later".into(),
        }],
        has_frontmatter: true,
        declared_type: true,
    };
    let today = Date::parse("2026-06-11").unwrap();
    assert_eq!(note.freshness(today, 180), Freshness::Fresh { days: 10 });
    assert_eq!(note.freshness(today, 5), Freshness::Stale { days: 10, stale_after_days: 5 });
    // A future date is never stale and never negative.
    assert_eq!(note.freshness(Date::parse("2026-01-01").unwrap(), 1), Freshness::Fresh { days: 0 });
}

#[test]
fn validation_never_moves_renames_or_deletes_a_file() {
    let (_tmp, root) = copy();
    #[cfg(unix)]
    {
        let elsewhere = root.parent().unwrap().join("Outside");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("linked")).unwrap();
    }
    let before = validate::snapshot(&root);
    let report = validate::validate(&scope(&root), &rules());
    let after = validate::snapshot(&root);
    assert_eq!(before, after, "validation must not touch the vault");
    #[cfg(unix)]
    {
        let link = report.findings.iter().find(|f| f.code == "symlink").expect("symlink finding");
        assert_eq!(link.file, "linked");
        assert_eq!(link.level, Level::Warn);
    }
}

#[test]
fn a_note_outside_the_scope_is_invisible() {
    let (_tmp, root) = copy();
    // A sibling project and a personal area inside the same vault root.
    std::fs::create_dir_all(root.join("Projects/beta")).unwrap();
    std::fs::write(root.join("Projects/beta/index.md"), "---\nproject: beta\ntype: index\n---\n# beta\n").unwrap();
    std::fs::create_dir_all(root.join("Personal")).unwrap();
    std::fs::write(root.join("Personal/me.md"), "---\nproject: alpha\ntype: wiki\n---\n# me\n").unwrap();

    let alpha = vault::resolve_scope(
        &root.join("Projects/alpha").display().to_string(),
        &[root.display().to_string()],
        Path::new("/"),
        &VaultPolicy::default(),
    )
    .unwrap();
    let report = validate::validate(&alpha, &rules());
    assert!(report.notes.iter().all(|n| !n.path.contains("beta") && !n.path.contains("Personal")), "{:?}", report.notes);
}

#[test]
fn the_project_mapping_is_one_subdirectory_per_project_and_refuses_leaks() {
    let (_tmp, root) = copy();
    std::fs::create_dir_all(root.join("Projects/beta")).unwrap();
    let roots = vec![root.display().to_string()];
    let home = root.parent().unwrap();

    let map = ProjectMap::build(
        &[
            ("alpha".into(), root.join("Projects/alpha").display().to_string(), roots.clone()),
            ("beta".into(), root.join("Projects/beta").display().to_string(), roots.clone()),
        ],
        home,
        &VaultPolicy::default(),
    )
    .unwrap();
    assert_eq!(map.len(), 2);
    assert_eq!(
        map.get("alpha").unwrap().scope.directory,
        std::fs::canonicalize(root.join("Projects/alpha")).unwrap()
    );

    // A path outside every configured root, a duplicated project and a shared
    // directory are all refused, each addressed to its project.
    let problems = ProjectMap::build(
        &[
            ("alpha".into(), root.join("Projects/alpha").display().to_string(), roots.clone()),
            ("gamma".into(), "/etc".into(), roots.clone()),
            ("alpha".into(), root.join("Projects/beta").display().to_string(), roots.clone()),
            ("delta".into(), root.join("Projects/alpha").display().to_string(), roots.clone()),
        ],
        home,
        &VaultPolicy::default(),
    )
    .unwrap_err();
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert_eq!(problems.iter().filter(|p| p.project == "alpha").count(), 1);
    assert!(problems.iter().any(|p| p.project == "gamma" && p.problem.contains("escapes")));
    assert!(problems.iter().any(|p| p.project == "delta" && p.problem.contains("also mapped")));
}

#[test]
fn the_vault_root_needs_confirmation_and_a_personal_vault_is_never_opened() {
    let (_tmp, root) = copy();
    let strict = VaultPolicy::default();
    let root_s = root.display().to_string();
    let err = vault::resolve_scope(&root_s, &[root_s.clone()], Path::new("/"), &strict).unwrap_err();
    assert_eq!(err, ScopeError::RootNeedsConfirmation);

    let personal = root.parent().unwrap().join("Creative Vault");
    copy_tree(&root, &personal);
    let err = vault::resolve_scope(
        &personal.join("Projects/alpha").display().to_string(),
        &[personal.display().to_string()],
        Path::new("/"),
        &strict,
    )
    .unwrap_err();
    assert!(matches!(err, ScopeError::RefusedVault(_)), "{err}");
}

/// The fixture must not carry a real machine path, a secret, or a real vault path.
///
/// HO-41's acceptance criteria include "no vault content or machine path is
/// committed". This is the repository scan: every text file in the fixture is read
/// and checked against the shapes that would mean a leak.
#[test]
fn the_fixture_contains_no_real_path_or_secret() {
    let root = fixture();
    let mut files = 0;
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                stack.push(path);
                continue;
            }
            files += 1;
            let text = std::fs::read_to_string(&path).unwrap();
            let name = path.strip_prefix(&root).unwrap().display().to_string();
            for forbidden in [
                "/home/", "/Users/", "/var/tmp/", "/tmp/", "Dropbox/", "Obsidian Vault/", "~/.config/", "~/Work/",
            ] {
                assert!(!text.contains(forbidden), "{name} contains {forbidden:?}");
            }
            for shape in ["sk-", "ghp_", "AKIA", "-----BEGIN", "xoxb-", "AIza", "password:"] {
                assert!(!text.contains(shape), "{name} contains {shape:?}");
            }
        }
    }
    assert!(files >= 10, "only {files} fixture files found");
}

#[test]
fn settings_default_to_no_scope_until_one_is_configured() {
    let entry = |json: serde_json::Value| rally_config::Entry::Document {
        path: Some(PathBuf::from("rally.json")),
        info: rally_config::Info::from_value(&json).expect("a valid document"),
        integration: None,
        wellknown: None,
    };
    let none = vec![entry(serde_json::json!({}))];
    assert!(rally_core::knowledge::settings(&none).is_none());

    let root = fixture();
    let configured = vec![entry(serde_json::json!({
        "knowledge": {
            "vault": root.join("Projects/alpha").display().to_string(),
            "vault_roots": [root.display().to_string()],
            "budget_tokens": 4000,
            "stale_after_days": 30
        }
    }))];
    let settings = rally_core::knowledge::settings(&configured).expect("configured");
    assert_eq!(settings.budget_tokens, 4000);
    assert_eq!(settings.stale_after_days, 30);
    // The root-by-itself refusal applies here too: the configured path is a
    // subdirectory, so it resolves.
    let scope = settings.scope(Path::new("/")).unwrap();
    assert_eq!(scope.directory, std::fs::canonicalize(root.join("Projects/alpha")).unwrap());

    let disabled = vec![entry(serde_json::json!({
        "knowledge": {"enabled": false, "vault": "/anywhere"}
    }))];
    assert!(rally_core::knowledge::settings(&disabled).is_none());
}
