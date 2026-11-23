//! `session.import`: pick another coding app's chat history and import it into rally's own database.
//!
//! The picker is keyboard only: every source is a row, `enter` imports the selected one and `esc` cancels. A row
//! that cannot be imported stays visible with its reason, so the list is the same on every machine and a missing
//! app reads as an explanation instead of an empty dialog. (`Opt::disabled` is not used for that: the dialog's
//! `filtered()` skips disabled rows, so a disabled source would vanish instead of explaining itself. The reason is
//! kept in the dialog's data and checked on `enter`.)
//!
//! The work itself is [`rally_core::import::import`], the same function `rally session import-app <source>` calls.
//! It runs off the UI thread, and the result arrives as a toast; a failure is an error toast, never a panic.

use super::{App, Toast};
use crate::ui::dialog::{Action, Dialog, Opt, Select, Size};
use rally_core::import::{self, ImportOutcome, SourceInfo};
use serde_json::json;

/// The dialog purpose (`Outcome`s come back tagged with it).
pub const PURPOSE: &str = "import";

impl App {
    /// Open the import picker: one row per known source, with its path and counts or the reason it is unavailable.
    pub fn open_import_dialog(&mut self) {
        // The import writes to this machine's database, so it only means anything while the server the TUI talks to
        // is the one on this machine; with `--server` the chats would land somewhere the list never reads.
        if !self.opts.local_server {
            self.toast(Toast::new("warning", "Importing reads this machine's chat history; it needs a local server").duration(8000));
            return;
        }
        // Detection reads another app's database header and walks its session files, so it does not belong on the
        // render path; the dialog opens on the next frame with the rows filled in.
        let mut sel = Select::new("Import chats from another app", vec![]);
        // Three fixed rows: a search field would filter nothing.
        sel.render_filter = false;
        sel.empty = Some("Looking for chat history…".into());
        sel.hints_right = vec![("import".into(), "enter".into())];
        sel.actions = vec![Action::key("ctrl+r")];
        let mut d = Dialog::select(PURPOSE, sel, Size::Large);
        d.data = json!({});
        self.open_dialog(d);
        self.spawn(async { Ok(import::detect_sources()) }, |app, r| {
            let Ok(sources) = r else { return };
            app.fill_import_dialog(&sources);
        });
    }

    /// Replace the picker's rows with the detected sources (keeping the current selection when it survives).
    pub(super) fn fill_import_dialog(&mut self, sources: &[SourceInfo]) {
        let rows = import::picker_rows(sources);
        let Some(d) = self.dialogs.iter_mut().rev().find(|d| d.purpose == PURPOSE) else { return };
        // Unavailable sources are listed with their reason but cannot be imported; the reason is kept here so
        // `enter` can explain it instead of starting a doomed import.
        let unavailable: serde_json::Map<String, serde_json::Value> =
            rows.iter().filter(|r| r.disabled).map(|r| (r.value.clone(), json!(r.detail))).collect();
        d.data = json!({ "unavailable": unavailable });
        let Some(sel) = d.sel() else { return };
        let previous = sel.selected_value();
        sel.options = rows
            .into_iter()
            .map(|r| Opt::new(r.title, r.value).desc(r.detail))
            .collect();
        sel.empty = Some("No importable app found".into());
        sel.no_match = Some("No importable app found".into());
        sel.selected = previous
            .and_then(|v| sel.visible().iter().position(|i| sel.options[*i].value == v))
            .unwrap_or(0);
        self.dirty = true;
    }

    /// `enter` on a row: import that app into rally's database, then reload the session list.
    pub(super) fn import_selected(&mut self, source: &str) {
        let Some((name, unavailable)) = self.dialogs.last().and_then(|d| match &d.body {
            crate::ui::dialog::Body::Select(s) => {
                let o = s.options.iter().find(|o| o.value == source)?;
                let reason = d.data.get("unavailable").and_then(|u| u.get(source)).and_then(|r| r.as_str()).map(str::to_string);
                Some((o.title.clone(), reason))
            }
            _ => None,
        }) else {
            return;
        };
        if let Some(detail) = unavailable {
            // A row that cannot be imported still has to explain itself, and the picker stays open for another try.
            self.toast(Toast::new("warning", detail).title(format!("Nothing to import from {name}")));
            return;
        }
        self.dialogs.clear();
        self.info(&format!("Importing chats from {name}…"));
        let dest = rally_util::Global::resolve().database(rally_util::version::CHANNEL);
        let id = source.to_string();
        self.spawn(
            async move {
                // A full opencode copy moves ~15k rows, so keep it off the async runtime's worker threads.
                let outcome = tokio::task::spawn_blocking(move || import::import(&id, &dest)).await??;
                Ok(outcome)
            },
            move |app, r| match r {
                Ok(outcome) => app.import_finished(&name, &outcome),
                Err(e) => app.toast(Toast::new("error", crate::api::error_message(&e)).title(format!("Could not import from {name}"))),
            },
        );
    }

    /// A finished import: the counts as a toast, and the session list reloaded so the new chats appear.
    pub(super) fn import_finished(&mut self, name: &str, outcome: &ImportOutcome) {
        if outcome.imported_sessions == 0 && outcome.skipped_sessions == 0 {
            self.toast(Toast::new("warning", format!("Nothing to import from {name}")).title("Nothing to import"));
            return;
        }
        self.toast(Toast::new("success", outcome.summary(name)).title("Import complete"));
        // The new sessions exist in the database now; reload the catalogs that read it.
        self.import_reload_sessions();
    }

    /// Re-read the session list and project names after an import.
    ///
    /// The import writes through its own connection, so the server publishes no events for those rows and the
    /// store would keep the old list: the newest sessions have to be fetched again for the new chats to appear
    /// (in tabs and the palette, not only in an open session dialog).
    fn import_reload_sessions(&mut self) {
        let c = self.client.clone();
        self.spawn(
            async move {
                let params = [("limit", "50".to_string()), ("order", "desc".into()), ("parentID", "null".into()), ("archived", "false".into())];
                Ok(c.session_list(&params).await?.data)
            },
            |app, r| {
                if let Ok(list) = r {
                    for s in list {
                        app.store.remember(s);
                    }
                    app.dirty = true;
                }
                if app.dialogs.iter().any(|d| d.purpose == "session") {
                    app.search_sessions(app.session_search.query.clone());
                }
            },
        );
        let c = self.client.clone();
        self.spawn(async move { c.projects().await }, |app, r| {
            if let Ok(list) = r {
                app.remember_project_names(&list);
            }
        });
    }
}
