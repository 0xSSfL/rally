//! `session.import`: pick another coding app's chat history and import it into the environment you are connected to.
//!
//! The import runs **on the server**, over the TUI's ordinary HTTP client (`GET /api/rally/import/sources`,
//! `POST /api/rally/import`). For a remote environment that client already goes through the relay-backed loopback
//! proxy, so a plain call is all there is: the same code path imports this machine's history when you are local and
//! the peer's history when you have switched to `scraping`. There is deliberately no "local server" gate — after a
//! switch that launch flag is stale, and the old gate is what made `/import-app` import the wrong machine's chats.
//!
//! The picker is keyboard only: every source is a row, `enter` imports the selected one and `esc` cancels. A row that
//! cannot be imported stays visible with its reason, so the list is the same on every machine and a missing app reads
//! as an explanation instead of an empty dialog. The rows describe the *server's* machine: its paths, its counts.
//!
//! A peer running an older build has no `/api/rally/import/sources` and answers `404` (a build that has the route but
//! no importer answers `501`). That is not a failure to report generically: it means "upgrade that machine", so
//! [`too_old_message`] words it that way and the picker shows it instead of an empty list.

use super::{App, Toast};
use crate::api::types::{ImportSource, ImportSummary};
use crate::ui::dialog::{Action, Dialog, Opt, Select, Size};
use serde_json::json;

/// The dialog purpose (`Outcome`s come back tagged with it).
pub const PURPOSE: &str = "import";

/// The sentence for a peer whose rally cannot import, or `None` when the status is a real failure.
///
/// `404`: no such route (an older build). `501`: the route exists but the running binary registered no importer.
/// Both mean the same thing to the user — that machine's rally is too old for `/import-app` — and both are
/// distinguishable from a genuine error (a `500`, a transport failure), which keeps its own message.
pub fn too_old_message(status: u16) -> Option<String> {
    matches!(status, 404 | 501).then(|| {
        format!(
            "This machine's rally server ({status}) is too old to import chats. Upgrade rally on that machine, then try again."
        )
    })
}

/// A picker row: the app, its path and its counts, or the reason it cannot be imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub value: String,
    pub title: String,
    pub detail: String,
    pub disabled: bool,
}

/// The picker's rows from the server's sources. An unavailable source is still a row (with its reason) so the list
/// is the same on every machine; the caller must not act on a `disabled` row.
///
/// The path is shown exactly as the server reported it: it is a path on *that* machine, so abbreviating it against
/// this terminal's home would be a lie.
pub fn picker_rows(sources: &[ImportSource]) -> Vec<Row> {
    sources
        .iter()
        .map(|s| Row {
            value: s.id.clone(),
            title: if s.name.is_empty() { s.id.clone() } else { s.name.clone() },
            detail: match (&s.reason, s.available) {
                (Some(reason), false) => format!("{} — {reason}", s.path),
                _ => format!("{} — {}", s.path, counts(s.sessions, s.messages)),
            },
            disabled: !s.available,
        })
        .collect()
}

impl ImportSummary {
    /// One line for a toast. Skipped rows were already in the destination, so a second import reads as
    /// "0 imported, all of it already present" rather than as a failure.
    pub fn summary(&self, source: &str) -> String {
        let mut line = format!(
            "Imported {} and {} from {source}",
            counted(self.imported_sessions, "session", "sessions"),
            counted(self.imported_messages, "message", "messages")
        );
        let mut skipped = Vec::new();
        if self.skipped_sessions > 0 {
            skipped.push(counted(self.skipped_sessions, "session", "sessions"));
        }
        if self.skipped_messages > 0 {
            skipped.push(counted(self.skipped_messages, "message", "messages"));
        }
        if !skipped.is_empty() {
            line.push_str(&format!(" ({} already present)", skipped.join(" and ")));
        }
        if self.skipped_events > 0 {
            line.push_str(&format!(", {} with no rally equivalent skipped", counted(self.skipped_events, "entry", "entries")));
        }
        line
    }
}

impl App {
    /// Open the import picker: one row per source on the connected server, with its path and counts or the reason it
    /// is unavailable. Every environment works: the import runs where the server is.
    pub fn open_import_dialog(&mut self) {
        // Detection opens another app's database header and walks its session files, so it does not belong on the
        // render path; the dialog opens on the next frame with the rows filled in.
        let mut sel = Select::new("Import chats from another app", vec![]);
        // A handful of fixed rows: a search field would filter nothing.
        sel.render_filter = false;
        sel.empty = Some("Looking for chat history…".into());
        sel.hints_right = vec![("import".into(), "enter".into())];
        sel.actions = vec![Action::key("ctrl+r")];
        let mut d = Dialog::select(PURPOSE, sel, Size::Large);
        d.data = json!({});
        self.open_dialog(d);
        let c = self.client.clone();
        self.spawn(async move { c.rally_import_sources().await }, |app, r| match r {
            Ok(sources) => app.fill_import_dialog(&sources),
            Err(e) => app.import_load_failed(&e),
        });
    }

    /// Replace the picker's rows with the server's sources (keeping the current selection when it survives).
    pub(super) fn fill_import_dialog(&mut self, sources: &[ImportSource]) {
        let rows = picker_rows(sources);
        let Some(d) = self.dialogs.iter_mut().rev().find(|d| d.purpose == PURPOSE) else { return };
        // Unavailable sources are listed with their reason but cannot be imported; the reason is kept here so
        // `enter` can explain it instead of starting a doomed import.
        let unavailable: serde_json::Map<String, serde_json::Value> =
            rows.iter().filter(|r| r.disabled).map(|r| (r.value.clone(), json!(r.detail))).collect();
        d.data = json!({ "unavailable": unavailable });
        let Some(sel) = d.sel() else { return };
        let previous = sel.selected_value();
        sel.options = rows.into_iter().map(|r| Opt::new(r.title, r.value).desc(r.detail)).collect();
        sel.empty = Some("No importable app found".into());
        sel.no_match = Some("No importable app found".into());
        sel.selected = previous
            .and_then(|v| sel.visible().iter().position(|i| sel.options[*i].value == v))
            .unwrap_or(0);
        self.dirty = true;
    }

    /// The sources could not be read: an old peer explains itself in the picker (and as a toast), anything else is
    /// the usual error toast with the picker gone.
    pub(super) fn import_load_failed(&mut self, e: &anyhow::Error) {
        if let Some(message) = old_peer(e) {
            let Some(d) = self.dialogs.iter_mut().rev().find(|d| d.purpose == PURPOSE) else { return };
            if let Some(sel) = d.sel() {
                sel.options.clear();
                sel.empty = Some(message.clone());
            }
            self.dirty = true;
            self.toast(Toast::new("warning", message).title("Cannot import here").duration(10_000));
            return;
        }
        self.dialogs.retain(|d| d.purpose != PURPOSE);
        self.toast(Toast::new("error", crate::api::error_message(e)).title("Could not look for chat history"));
    }

    /// `enter` on a row: import that app on the connected server, then reload the session list.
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
        let c = self.client.clone();
        let id = source.to_string();
        self.spawn(async move { c.rally_import(&id).await }, move |app, r| match r {
            Ok(summary) => app.import_finished(&name, &summary),
            Err(e) => {
                let message = old_peer(&e).unwrap_or_else(|| crate::api::error_message(&e));
                app.toast(Toast::new("error", message).title(format!("Could not import from {name}")));
            }
        });
    }

    /// A finished import: the counts as a toast, and the session list reloaded so the new chats appear.
    pub(super) fn import_finished(&mut self, name: &str, summary: &ImportSummary) {
        if summary.imported_sessions == 0 && summary.skipped_sessions == 0 {
            self.toast(Toast::new("warning", format!("Nothing to import from {name}")).title("Nothing to import"));
            return;
        }
        self.toast(Toast::new("success", summary.summary(name)).title("Import complete"));
        // The new sessions exist in the server's database now; reload the catalogs that read it.
        self.import_reload_sessions();
    }

    /// Re-read the session list and project names after an import.
    ///
    /// The rows were written by the importer's own connection, so the server publishes no events for them and the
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

/// The upgrade sentence when `e` is a `404`/`501` from the endpoint (an old peer), else `None`.
fn old_peer(e: &anyhow::Error) -> Option<String> {
    let api = e.downcast_ref::<crate::api::ApiError>()?;
    too_old_message(api.status)
}

/// `58 sessions · 14,267 messages`
fn counts(sessions: u64, messages: u64) -> String {
    format!("{} · {}", counted(sessions, "session", "sessions"), counted(messages, "message", "messages"))
}

fn counted(n: u64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{} {many}", thousands(n)) }
}

fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}
