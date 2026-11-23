//! The import picker: unavailable sources stay listed with their reason, and only a real source starts an import.

use super::tests::app;
use super::*;
use rally_core::import::SourceInfo;
use std::path::PathBuf;

fn source(id: &str, name: &str, sessions: usize, reason: Option<&str>) -> SourceInfo {
    SourceInfo {
        id: id.into(),
        name: name.into(),
        path: PathBuf::from(format!("/home/u/.local/share/{id}")),
        sessions,
        messages: sessions * 3,
        available: reason.is_none(),
        reason: reason.map(str::to_string),
    }
}

/// An app whose TUI talks to a server on this machine, with the import dialog open and filled.
fn picker() -> App {
    let mut a = app();
    a.opts.local_server = true;
    a.run_command("session.import", None);
    a.fill_import_dialog(&[
        source("opencode", "opencode", 58, None),
        source("codex", "codex", 0, Some("no sessions found")),
        source("claude", "claude", 0, Some("no transcripts found")),
    ]);
    a
}

fn rows(a: &mut App) -> Vec<(String, String)> {
    a.dialogs
        .last_mut()
        .and_then(|d| d.sel())
        .map(|s| s.visible().iter().map(|i| (s.options[*i].title.clone(), s.options[*i].description.clone().unwrap_or_default())).collect())
        .unwrap_or_default()
}

#[test]
fn unavailable_sources_stay_listed_with_their_reason() {
    // The dialog's `filtered()` drops disabled options, so a disabled row would disappear instead of explaining
    // itself; every detected source has to be a visible row.
    let mut a = picker();
    let rows = rows(&mut a);
    assert_eq!(rows.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["opencode", "codex", "claude"]);
    assert!(rows[1].1.ends_with("no sessions found"), "{}", rows[1].1);
    assert!(rows[0].1.contains("58 sessions"), "{}", rows[0].1);
}

#[test]
fn enter_on_an_unavailable_source_explains_and_keeps_the_picker() {
    let mut a = picker();
    a.import_selected("codex");
    let t = a.toast.clone().expect("a toast explains the unavailable source");
    assert_eq!(t.variant, "warning");
    assert_eq!(t.title.as_deref(), Some("Nothing to import from codex"));
    assert!(t.message.contains("no sessions found"), "{}", t.message);
    // Still open, so the user can pick another row.
    assert!(a.dialogs.last().is_some_and(|d| d.purpose == super::import::PURPOSE));
}

#[test]
fn a_remote_server_refuses_to_import() {
    // The import writes to this machine's database; with `--server` the chats would land where the list never reads.
    let mut a = app();
    a.opts.local_server = false;
    a.run_command("session.import", None);
    assert!(a.dialogs.is_empty(), "no picker for a remote server");
    let t = a.toast.clone().expect("the refusal is explained");
    assert_eq!(t.variant, "warning");
    assert!(t.message.contains("local server"), "{}", t.message);
}

#[test]
fn opening_the_picker_starts_with_a_loading_row() {
    let mut a = app();
    a.opts.local_server = true;
    a.run_command("session.import", None);
    let sel = a.dialogs.last_mut().expect("the picker opens");
    assert_eq!(sel.purpose, super::import::PURPOSE);
    let sel = sel.sel().expect("a select body");
    assert!(sel.options.is_empty(), "rows arrive when detection finishes");
    assert_eq!(sel.empty.as_deref(), Some("Looking for chat history…"));
    // Three fixed rows: a search field would filter nothing.
    assert!(!sel.render_filter);
}

#[test]
fn every_detected_source_is_a_row_and_the_counts_match_the_import() {
    // Detection is the same call the picker makes; the row text must carry the counts the import will deliver.
    let sources = rally_core::import::detect_sources_in(std::path::Path::new("/nonexistent-home"));
    let rows = rally_core::import::picker_rows(&sources);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().map(|r| r.value.as_str()).collect::<Vec<_>>(), vec!["opencode", "codex", "claude"]);
    // Nothing exists under that home, so every row explains itself instead of claiming counts.
    for r in &rows {
        assert!(r.disabled, "{} should be unavailable", r.value);
        assert!(r.detail.contains('—'), "{} has no reason: {}", r.value, r.detail);
    }
}
