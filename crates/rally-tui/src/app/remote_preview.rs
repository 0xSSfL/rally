//! Read-only preview of a chat that lives on another machine.
//!
//! `ctrl+tab` walks the same fleet rail as `enter`, but a remote chat must not switch the whole
//! TUI: the local session, its drafts, its SSE stream and its model stay put. The preview keeps a
//! separate [`Client`] (pointed at the machine's endpoint for as long as the dialog is open), a
//! separate [`Store`], and its own shell-output map. No clone of the app's client is reused, so a
//! switch elsewhere cannot carry the preview to another server mid-read.
//!
//! This module owns the *state and transport*. Rendering uses [`App::render_store_transcript_lines`]
//! and the shared `TextDialog`, keyed on the preview's own store.

use super::{App, Toast, fleet};
use crate::api::types::Message;
use crate::api::{Client, Endpoint};
use crate::store::Store;
use crate::ui::dialog::{Body, Dialog, Size, TextDialog};
use crate::ui::text::SLine;
use crate::util::locale;
use std::collections::HashMap;

/// Dialog purpose. `dialog_outcome` clears the preview when this dialog leaves the stack.
pub const PURPOSE: &str = "fleet-preview";

/// One open remote-chat preview.
pub struct RemotePreview {
    /// The machine this belongs to, shown in the banner and used to label the dialog.
    pub machine: fleet::RemoteMachine,
    /// The chat id on that machine's server.
    pub sid: String,
    /// Scoped client, resolved once when the preview opened. No SSE, no writes.
    pub client: Client,
    /// Scoped store: sessions, messages, pending items and shell output for this chat only.
    pub store: Store,
    pub shell_output: HashMap<String, String>,
    /// Rendered transcript (rebuilt when a fetch lands or the width changes).
    pub lines: Vec<SLine>,
    /// Width the lines were rendered at; a resize rebuilds them.
    pub width: usize,
    /// True until both requests answer. Errors are shown as a line, never a toast.
    pub loading: bool,
    pub error: Option<String>,
}

impl RemotePreview {
    pub fn new(machine: fleet::RemoteMachine, sid: String, endpoint: Endpoint, directory: String) -> RemotePreview {
        RemotePreview {
            machine,
            sid,
            client: Client::new(&endpoint.url, endpoint.password.as_deref(), &directory),
            store: Store::new(&directory),
            shell_output: HashMap::new(),
            lines: Vec::new(),
            width: 0,
            loading: true,
            error: None,
        }
    }

    /// Build the dialog shown on screen. Kept here so the banner and the read-only framing live
    /// next to the state they describe; [`App`] only supplies the current width and theme.
    pub fn dialog(&self, app: &App) -> Dialog {
        let t = app.theme();
        let title = self
            .store
            .session(&self.sid)
            .map(|s| s.display_title())
            .unwrap_or_else(|| self.sid.clone());
        let mut pre = vec![
            SLine::new(vec![
                crate::ui::text::seg("Read-only: ", crate::ui::text::fg(t.text.feedback.warning.base)),
                crate::ui::text::seg(format!("{} · {}", self.machine.name, locale::usd(self.store.session(&self.sid).map(|s| s.cost).unwrap_or(0.0))), crate::ui::text::fg(t.text.muted)),
            ]),
            SLine::blank(),
        ];
        if self.loading {
            pre.push(SLine::new(vec![crate::ui::text::seg("Loading chat…", crate::ui::text::fg(t.text.muted))]));
        }
        if let Some(e) = &self.error {
            pre.push(SLine::new(vec![crate::ui::text::seg(format!("Could not load the chat: {e}"), crate::ui::text::fg(t.text.feedback.error.base))]));
        }
        let dialog = TextDialog {
            title,
            pre,
            lines: self.lines.clone(),
            height: Some(24),
            ..Default::default()
        };
        let mut d = Dialog::new(PURPOSE, Body::Text(Box::new(dialog)));
        d.size = Size::XLarge;
        d
    }
}

impl App {
    /// Open (or replace) the read-only preview of a fleet chat. A machine we cannot resolve is
    /// reported through the switch hook's error or `Ok(None)`; the caller owns that toast.
    pub fn open_remote_preview(&mut self, machine: fleet::RemoteMachine, chat: &fleet::FleetChat) -> bool {
        let Some(hook) = self.opts.switch_env.clone() else {
            self.toast(Toast::new("warning", format!("{} cannot be reached from here", machine.name)));
            return false;
        };
        let endpoint = match hook.resolve(&machine) {
            Ok(Some(e)) => e,
            Ok(None) => {
                self.toast(Toast::new("warning", format!("{} cannot be reached from here", machine.name)));
                return false;
            }
            Err(e) => {
                self.toast_error(&e);
                return false;
            }
        };
        let dir = self
            .fleet
            .snapshot
            .as_ref()
            .and_then(|s| s.machines.iter().find(|(m, _)| m.id == machine.id))
            .and_then(|(_, sessions)| sessions.iter().find(|r| r.session.id == chat.id))
            .map(|r| r.session.location.directory.clone())
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| self.opts.directory.clone());
        self.remote_preview = Some(RemotePreview::new(machine, chat.id.clone(), endpoint, dir));
        // A preview is a single dialog: opening another chat replaces it rather than stacking.
        self.dialogs.retain(|d| d.purpose != PURPOSE);
        self.dialogs.push(self.remote_preview.as_ref().unwrap().dialog(self));
        self.fetch_remote_preview();
        true
    }

    /// Fetch the scoped session and its *whole* transcript, one page at a time, until the server
    /// says there is no older page. Every callback checks that the dialog and the preview are still
    /// the one that started them, so closing or switching chats mid-flight can never put another
    /// machine's messages into the current dialog.
    pub fn fetch_remote_preview(&mut self) {
        let Some(p) = self.remote_preview.as_ref() else { return };
        let client = p.client.clone();
        let sid = p.sid.clone();
        let machine = p.machine.clone();
        let want = sid.clone();
        let want_id = machine.id.clone();
        self.spawn(
            async move {
                let info = client.session_get(&sid).await?;
                // `messages` is newest-first; every page but the last carries a cursor into older
                // messages. Keep following it so a long chat shows its full transcript, like the
                // routed session does via `fetch_older`.
                let mut pages: Vec<Vec<serde_json::Value>> = Vec::new();
                let mut cursor: Option<String> = None;
                loop {
                    let page = client.messages_refs(&sid, 200, cursor.as_deref()).await?;
                    pages.push(page.data);
                    match page.cursor.next {
                        Some(c) if pages.len() < 50 => cursor = Some(c),
                        _ => break,
                    }
                }
                // Newest page first; older pages appended after it keeps `apply_messages`'s
                // newest-first contract intact when it reverses the lot into chronological order.
                let all: Vec<serde_json::Value> = pages.into_iter().flatten().collect();
                Ok((sid, info, all))
            },
            move |app, r| {
                // Only the still-open preview for this machine and chat accepts the answer.
                let still = app
                    .dialogs
                    .last()
                    .is_some_and(|d| d.purpose == PURPOSE)
                    && app.remote_preview.as_ref().is_some_and(|p| p.sid == want && p.machine.id == want_id);
                if !still {
                    return;
                }
                match r {
                    Ok((sid, info, data)) => {
                        let width = {
                            let p = app.remote_preview.as_mut().unwrap();
                            p.loading = false;
                            if p.width == 0 {
                                p.width = (app.size.0.min(116) as usize).saturating_sub(8).max(40);
                            }
                            p.store.remember(info);
                            let msgs: Vec<Message> = data.into_iter().filter_map(Message::from_value).collect();
                            p.store.apply_messages(&sid, msgs, None);
                            p.width
                        };
                        let lines = app.render_remote_preview_lines(width);
                        app.remote_preview.as_mut().unwrap().lines = lines;
                    }
                    Err(e) => {
                        let p = app.remote_preview.as_mut().unwrap();
                        p.loading = false;
                        p.error = Some(crate::api::error_message(&e));
                    }
                }
                app.redraw_remote_preview();
            },
        );
    }

    /// Is the open preview still fetching? Used by the draw pass to avoid rebuilding lines for a
    /// transcript that has not arrived yet.
    pub(crate) fn loading_remote_preview(&self) -> bool {
        self.dialogs.last().is_some_and(|d| d.purpose == PURPOSE) && self.remote_preview.as_ref().is_some_and(|p| p.loading)
    }

    /// Render the open preview's transcript from its own store at the current width. One owner for
    /// the store/dialog split, so the fetch, the resize path and the dialog redraw cannot drift.
    pub(crate) fn render_remote_preview_lines(&self, width: usize) -> Vec<SLine> {
        let Some(p) = self.remote_preview.as_ref() else { return Vec::new() };
        let home = p.store.session(&p.sid).map(|s| s.location.directory.clone()).unwrap_or_default();
        self.render_store_transcript_lines(&p.store, &p.shell_output, &p.sid, width.max(40), home)
    }

    /// Re-render the preview's messages at a new terminal width and replace the dialog body.
    pub(crate) fn refresh_remote_preview_width(&mut self, terminal_width: usize) {
        let dialog_width = (terminal_width.min(116)).saturating_sub(8).max(40);
        let Some(p) = self.remote_preview.as_ref() else { return };
        if p.width == dialog_width || p.lines.is_empty() {
            return;
        }
        let lines = self.render_remote_preview_lines(dialog_width);
        let p = self.remote_preview.as_mut().unwrap();
        p.width = dialog_width;
        p.lines = lines;
        self.redraw_remote_preview();
    }

    /// Replace the top dialog's body with the current preview lines (title, banner, error and all).
    fn redraw_remote_preview(&mut self) {
        let Some(p) = self.remote_preview.as_ref() else { return };
        let dialog = p.dialog(self);
        if let Some(d) = self.dialogs.last_mut().filter(|d| d.purpose == PURPOSE) {
            *d = dialog;
        }
        self.dirty = true;
    }
}
