//! The import picker: it works against any environment, unavailable sources stay listed with their reason, and an old
//! peer is reported as "upgrade that machine" rather than as an empty list or a generic error.

use super::import::{picker_rows, too_old_message, Row};
use super::tests::app;
use super::*;
use crate::api::types::{ImportSource, ImportSummary};

fn source(id: &str, sessions: u64, reason: Option<&str>) -> ImportSource {
    ImportSource {
        id: id.into(),
        name: id.into(),
        path: format!("/home/u/.local/share/{id}"),
        sessions,
        messages: sessions * 3,
        available: reason.is_none(),
        reason: reason.map(str::to_string),
    }
}

/// An app with the import dialog open and filled with `sources`.
fn picker_with(sources: &[ImportSource]) -> App {
    let mut a = app();
    a.open_import_dialog();
    a.fill_import_dialog(sources);
    a
}

fn picker() -> App {
    picker_with(&[
        source("opencode", 58, None),
        source("codex", 0, Some("no sessions found")),
        source("claude", 0, Some("no transcripts found")),
    ])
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
    // itself; every source the server reports has to be a visible row.
    let mut a = picker();
    let rows = rows(&mut a);
    assert_eq!(rows.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), vec!["opencode", "codex", "claude"]);
    assert!(rows[1].1.ends_with("no sessions found"), "{}", rows[1].1);
    assert!(rows[0].1.contains("58 sessions"), "{}", rows[0].1);
    // The path is the server's, shown verbatim: abbreviating it against this terminal's home would mislead.
    assert!(rows[0].1.starts_with("/home/u/.local/share/opencode"), "{}", rows[0].1);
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
fn the_picker_opens_on_a_remote_environment() {
    // The bug this pins: the import used to be gated on `opts.local_server` and imported *this* machine's history
    // even after a switch. It now runs on whatever server the TUI talks to, so no flag may refuse it — and the
    // stale `local_server` flag (still `true` after a switch) must not be what decides.
    for local_server in [true, false] {
        let mut a = app();
        a.opts.local_server = local_server;
        a.fleet.env = Some("scraping".into());
        a.run_command("session.import", None);
        let d = a.dialogs.last().expect("the picker opens");
        assert_eq!(d.purpose, super::import::PURPOSE, "local_server={local_server}");
        assert!(a.toast.is_none(), "no refusal toast, local_server={local_server}");
    }
}

#[test]
fn opening_the_picker_starts_with_a_loading_row() {
    let mut a = app();
    a.run_command("session.import", None);
    let sel = a.dialogs.last_mut().expect("the picker opens");
    assert_eq!(sel.purpose, super::import::PURPOSE);
    let sel = sel.sel().expect("a select body");
    assert!(sel.options.is_empty(), "rows arrive when the server answers");
    assert_eq!(sel.empty.as_deref(), Some("Looking for chat history…"));
    // A handful of fixed rows: a search field would filter nothing.
    assert!(!sel.render_filter);
}

#[test]
fn a_404_or_501_means_the_peer_is_too_old() {
    // The user's `scraping` box cannot be rebuilt quickly, so the message has to say what to do. Both statuses mean
    // "that build has no importer": 404 is a build without the route, 501 one that mounts it with nothing behind it.
    for status in [404, 501] {
        let message = too_old_message(status).expect("an upgrade notice");
        assert!(message.contains("too old"), "{message}");
        assert!(message.contains("Upgrade"), "{message}");
        assert!(message.contains(&status.to_string()), "{message}");
    }
    // A real failure keeps its own message instead of being blamed on the peer's age.
    for status in [400, 401, 403, 500, 502, 503] {
        assert_eq!(too_old_message(status), None, "{status}");
    }
}

#[test]
fn an_old_peer_explains_itself_instead_of_an_empty_list() {
    let mut a = app();
    a.open_import_dialog();
    let e = anyhow::Error::new(crate::api::ApiError {
        status: 404,
        tag: String::new(),
        message: String::new(),
        body: serde_json::Value::Null,
    });
    a.import_load_failed(&e);
    let t = a.toast.clone().expect("the upgrade notice is a toast");
    assert_eq!(t.variant, "warning");
    assert!(t.message.contains("too old"), "{}", t.message);
    // The picker stays open, saying the same thing where the rows would be, so the reason is not lost with the toast.
    let empty = a.dialogs.last_mut().and_then(|d| d.sel()).and_then(|s| s.empty.clone()).unwrap_or_default();
    assert_eq!(empty, t.message);
}

#[test]
fn a_real_failure_closes_the_picker_and_reports_the_error() {
    let mut a = app();
    a.open_import_dialog();
    let e = anyhow::Error::new(crate::api::ApiError {
        status: 500,
        tag: "ImportFailed".into(),
        message: "Could not look for chat history".into(),
        body: serde_json::Value::Null,
    });
    a.import_load_failed(&e);
    assert!(a.dialogs.is_empty(), "the picker closes on a real failure");
    let t = a.toast.clone().expect("an error toast");
    assert_eq!(t.variant, "error");
    assert!(t.message.contains("Could not look for chat history"), "{}", t.message);
}

#[test]
fn every_source_is_a_row_and_the_counts_match_what_the_import_delivers() {
    // The row text has to carry the counts the server will import, in the same words the CLI uses.
    let sources = vec![
        ImportSource { id: "opencode".into(), name: "opencode".into(), path: "/h/.local/share/opencode/opencode.db".into(), sessions: 1, messages: 1, available: true, reason: None },
        ImportSource { id: "codex".into(), name: "codex".into(), path: "/h/.codex/sessions".into(), sessions: 0, messages: 0, available: true, reason: None },
    ];
    let rows: Vec<Row> = picker_rows(&sources);
    assert_eq!(rows.iter().map(|r| r.value.as_str()).collect::<Vec<_>>(), vec!["opencode", "codex"]);
    assert!(!rows[0].disabled);
    assert!(rows[0].detail.ends_with("1 session · 1 message"), "{}", rows[0].detail);
    assert!(rows[1].detail.ends_with("0 sessions · 0 messages"), "{}", rows[1].detail);
    // A source with no name still gets a title.
    let unnamed = picker_rows(&[ImportSource { id: "opencode".into(), ..Default::default() }]);
    assert_eq!(unnamed[0].title, "opencode");
}

#[test]
fn the_summary_counts_imported_and_already_present_rows() {
    let first = ImportSummary { imported_sessions: 58, imported_messages: 14_267, ..Default::default() };
    assert_eq!(first.summary("opencode"), "Imported 58 sessions and 14,267 messages from opencode");

    let again = ImportSummary { skipped_sessions: 58, skipped_messages: 14_267, ..Default::default() };
    assert_eq!(
        again.summary("opencode"),
        "Imported 0 sessions and 0 messages from opencode (58 sessions and 14,267 messages already present)"
    );

    let one = ImportSummary { imported_sessions: 1, imported_messages: 2, skipped_events: 1, ..Default::default() };
    assert_eq!(one.summary("codex"), "Imported 1 session and 2 messages from codex, 1 entry with no rally equivalent skipped");
}

#[test]
fn a_finished_import_reports_and_an_empty_one_does_not() {
    let mut a = picker();
    a.import_finished("opencode", &ImportSummary { imported_sessions: 3, imported_messages: 9, ..Default::default() });
    let t = a.toast.clone().expect("the counts");
    assert_eq!(t.variant, "success");
    assert_eq!(t.title.as_deref(), Some("Import complete"));
    assert!(t.message.contains("Imported 3 sessions and 9 messages from opencode"), "{}", t.message);

    let mut b = picker();
    b.import_finished("codex", &ImportSummary::default());
    let t = b.toast.clone().expect("the empty import is a warning");
    assert_eq!(t.variant, "warning");
    assert_eq!(t.title.as_deref(), Some("Nothing to import"));
}

#[test]
fn on_this_machine_is_false_after_a_switch() {
    // `local_server` alone goes stale on a switch, and `fleet.env.is_none()` alone is true for `--server http://other`.
    let mut a = app();
    a.opts.local_server = true;
    a.fleet.env = None;
    assert!(a.on_this_machine());

    // A switch to another environment: the launch flag stays `true`, the flag that matters does not.
    a.fleet.env = Some("scraping".into());
    assert!(a.opts.local_server, "the launch flag is what goes stale");
    assert!(!a.on_this_machine(), "the peer's server is not this machine");

    // `--server http://other`: never local to begin with, even without a switch.
    let mut b = app();
    b.opts.local_server = false;
    b.fleet.env = None;
    assert!(!b.on_this_machine());
}

#[test]
fn a_pasted_attachment_advertises_its_path_only_on_this_machine() {
    // The reason `on_this_machine` exists: after a switch the path is this terminal's, and the peer cannot read it.
    let files = vec![serde_json::json!({ "uri": "data:image/png;base64,AQID", "name": "s.png", "path": "/home/u/s.png" })];
    let mut a = app();
    a.opts.local_server = true;
    a.fleet.env = None;
    assert!(
        crate::util::paths::prompt_files_for_server(files.clone(), a.on_this_machine())[0]
            .get("source")
            .is_some()
    );
    a.fleet.env = Some("scraping".into());
    assert!(
        crate::util::paths::prompt_files_for_server(files.clone(), a.on_this_machine())[0]
            .get("source")
            .is_none(),
        "the peer cannot read this terminal's path"
    );
}
