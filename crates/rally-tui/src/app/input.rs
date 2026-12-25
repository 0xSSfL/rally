//! Keyboard/mouse/paste dispatch (spec §5.7–5.8), prompt submission (§4.9), autocomplete (§4.7),
//! permission (§2.8) and form (§2.9) interaction.

use super::{AcItem, App, Autocomplete, FormUi, PermissionUi, Route, Toast};
use crate::api::types::*;
use crate::keymap::{Match, Stroke};
use crate::ui::dialog::{self, Body, DialogHit, Outcome};
use crate::ui::form as F;
use crate::ui::prompt::ChipKind;
use crate::ui::text::Click;
use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Global-mode command ids (active in every mode).
pub(super) const GLOBAL: &[&str] = &[
    "session.sidebar.toggle",
    "session.rail.toggle",
    "pane.focus.left",
    "pane.focus.right",
    "terminal.select",
    "terminal.toggle",
    "terminal.close",
    "terminal.next",
    "terminal.previous",
    "terminal.new",
    "terminal.split.side",
    "terminal.split.stack",
    "terminal.pane.close",
    "terminal.focus.left",
    "terminal.focus.down",
    "terminal.focus.up",
    "terminal.focus.right",
    "session.new",
    "session.list",
    "session.import",
    "open.menu",
    // Global since 2.2.7, so Ctrl+Z also suspends while a dialog or form is open.
    "terminal.suspend",
    "session.tab.next",
    "session.tab.previous",
    "session.tab.next_unread",
    "session.tab.previous_unread",
    "session.tab.close",
    "session.tab.reopen",
    "fleet.focus",
    "fleet.rail",
    "fleet.refresh",
    "fleet.next",
    "fleet.previous",
    "session.page.up",
    "session.page.down",
    "session.line.up",
    "session.line.down",
    "session.half.page.up",
    "session.half.page.down",
    "session.aside",
    "plugins.list",
    "copy.mode",
];

/// Base-mode command ids, in precedence order (session route, prompt, app).
pub(super) const BASE: &[&str] = &[
    "session.queued_prompts",
    "session.interrupt",
    "session.background",
    "prompt.queue",
    "prompt.history.previous",
    "prompt.history.next",
    "prompt.clear",
    "prompt.paste",
    "prompt.editor",
    "prompt.images.view",
    "session.timeline",
    "session.rename",
    "session.compact",
    "session.undo",
    "session.redo",
    "session.export",
    "messages.copy",
    "session.child.first",
    "session.parent",
    "session.first",
    "session.last",
    "session.messages_last_user",
    "command.palette.show",
    "model.list",
    "model.cycle_recent",
    "model.cycle_recent_reverse",
    "model.cycle_favorite",
    "model.cycle_favorite_reverse",
    "agent.list",
    "agent.cycle",
    "agent.cycle.reverse",
    "variant.cycle",
    "variant.list",
    "speed.cycle",
    "speed.list",
    "mcp.list",
    "usage.show",
    "provider.add",
    "provider.connect",
    "opencode.settings",
    "opencode.status",
    "location.reload",
    "opencode.debug",
    "theme.switch",
    "theme.switch_mode",
    "theme.mode.lock",
    "help.show",
    "docs.open",
    "app.toggle.animations",
    "app.toggle.file_context",
    "app.toggle.diffwrap",
    "app.toggle.paste_summary",
    "terminal.title.toggle",
    "session.toggle.thinking",
    "session.toggle.scrollbar",
    "session.toggle.exploration_grouping",
    "session.verbosity.cycle",
    "session.share",
    "session.copy",
    "session.copy.id",
    "session.fork",
    "session.message.next",
    "session.message.previous",
    "session.message.user.next",
    "session.message.user.previous",
    "app.exit",
];

pub(super) const INPUT: &[&str] = &[
    "input.submit",
    "input.newline",
    "input.move.left",
    "input.move.right",
    "input.move.up",
    "input.move.down",
    "input.line.home",
    "input.line.end",
    "input.visual.line.home",
    "input.visual.line.end",
    "input.buffer.home",
    "input.buffer.end",
    "input.delete.line",
    "input.delete.to.line.end",
    "input.delete.to.line.start",
    "input.backspace",
    "input.delete",
    "input.undo",
    "input.redo",
    "input.word.forward",
    "input.word.backward",
    "input.delete.word.forward",
    "input.delete.word.backward",
    // Not an `input.*` id: `dispatch` falls through to `run_command` for it. It sits here so the
    // key is offered only while the prompt is active.
    "voice.dictate",
];

impl App {
    fn prompt_width(&self) -> usize {
        let w = self.size.0 as usize;
        let pad = if w < 44 { 1 } else { 2 };
        let base = if self.session_id().is_some() { w.saturating_sub(if w < 44 { 2 } else { 4 }) } else { w.min(75 + 4).saturating_sub(4).min(75) };
        base.saturating_sub(1 + pad * 2).max(1)
    }

    pub(super) fn prompt_active(&self) -> bool {
        !self.panel_has_focus()
            && !self.composer_open()
            && self.dialogs.is_empty() && self.permission_ui.is_none() && self.form_ui.is_none() && self.active_permission().is_none() && self.active_form().is_none()
            && self.location_missing().is_none()
    }

    pub fn active_permission(&self) -> Option<PermissionRequest> {
        if self.autoaccept {
            return None;
        }
        let sid = self.session_id()?;
        // `permissions`: the session's own requests, then (for a root only) its descendants'. A subagent session
        // lists only its own (2.3.1, #64343; 2.3.0 listed none there).
        let mut ids = vec![sid.to_string()];
        if !self.session().is_some_and(|s| s.parent_id.is_some()) {
            ids.extend(self.store.family_of(sid).into_iter().filter(|id| id != sid));
        }
        ids.iter().find_map(|id| self.store.permissions.get(id).and_then(|l| l.first()).cloned())
    }

    pub fn active_form(&self) -> Option<(FormInfo, Option<LocationRef>)> {
        if let Some(sid) = self.session_id() {
            for id in self.store.family_of(sid).iter().chain(std::iter::once(&sid.to_string())) {
                if let Some(f) = self.store.forms.get(id).and_then(|l| l.first()) {
                    return Some(f.clone());
                }
            }
        }
        self.store.forms.get("global").and_then(|l| l.first()).cloned()
    }

    /// Entry point for a key press.
    pub fn on_key(&mut self, s: Stroke) {
        self.dirty = true;
        // While recording or transcribing, a plain escape stops the microphone before any other
        // escape binding (interrupt, dialog close, autocomplete hide) can consume it: otherwise
        // the capture would keep running with no visible way to stop it, and a transcript already
        // being produced would be auto-sent instead of discarded.
        if matches!(self.voice.phase, super::voice::Phase::Recording | super::voice::Phase::Transcribing)
            && s.name == "escape"
            && !s.ctrl
            && !s.meta
            && !s.super_
        {
            self.cancel_voice();
            return;
        }
        // Copy mode is modal: its keys never reach a binding or the prompt (priority above all).
        if self.copy_mode_key(&s) {
            return;
        }
        // Selection keys are intercepted before all bindings (priority 101).
        // In a focused terminal, only the FOCUSED PANE's own selection keeps
        // copy/Esc; a stale chat or other-pane selection is cleared and
        // Ctrl+C/Esc go to the program (SIGINT / program escape).
        if self.terminal_focused() {
            let own_rect = self.focused_pane_rect().map(super::terminal::pane_content_rect).unwrap_or(self.terminal_rect);
            let own = self.selection.as_ref().is_some_and(|sel| {
                sel.bounds.is_some_and(|b| b == own_rect)
            });
            if own && s.ctrl && s.name == "c" && self.selection_text().is_some() {
                // The focused pane's own selection: Ctrl+C copies it and does NOT also
                // SIGINT the program (even under copy-on-select, where the text was
                // already copied at drag time).
                self.copy_selection();
                self.selection = None;
                return;
            }
            if own && s.name == "escape" && !s.ctrl && !s.meta && !s.super_ {
                self.selection = None;
                return;
            }
            // Any other key clears the selection and reaches the program; a stale
            // selection from elsewhere is dropped the same way.
            self.selection = None;
        } else if self.text_selection_key(&s) {
            return;
        }
        if self.tab_menu.is_some() && self.tab_menu_key(&s.name, s.ctrl) {
            return;
        }
        if self.dialogs.is_empty() && self.terminal_key(&s) {
            return;
        }
        // `<leader>shift+f` opens the factory floor. There is no defs.rs entry (that table is not
        // F1's to own): match the parsed leader plus `shift+f` directly, then fall through to the
        // normal map if the stroke is anything else.
        if self.dialogs.is_empty()
            && !matches!(self.route, crate::Route::Factory)
            && !self.pending_keys.is_empty()
            && self.pending_keys.len() == 1
            && self.keybinds.is_leader(&self.pending_keys[0])
            && s.name == "f"
            && s.shift
            && !s.ctrl
            && !s.meta
            && !s.super_
            && !s.hyper
        {
            self.pending_keys.clear();
            self.pending_deadline = None;
            self.open_factory();
            return;
        }
        // Pending sequence handling.
        if !self.pending_keys.is_empty() {
            if s.name == "escape" && !s.ctrl {
                self.pending_keys.clear();
                self.pending_deadline = None;
                return;
            }
            if s.name == "backspace" && !s.ctrl {
                self.pending_keys.pop();
                if self.pending_keys.is_empty() {
                    self.pending_deadline = None;
                }
                return;
            }
        }
        let mut seq = self.pending_keys.clone();
        seq.push(s.clone());

        // The factory floor owns unmodified navigation keys while it is open. This sits before
        // INPUT/BASE so `j`/`k`/arrows move the selection instead of the prompt history; a leader
        // sequence (opened here) falls through to the normal keybinding map.
        if self.pending_keys.is_empty() && self.dialogs.is_empty() && self.factory_key(&s) {
            return;
        }
        // Modal dialogs.
        if !self.dialogs.is_empty() && self.pending_keys.is_empty() {
            // `ctrl+r` reloads `/health` from disk. Intercepted here, before the dialog's own key
            // handling, because `Outcome::Key` carries the stroke's name alone — a plain `r` in the
            // dialog must stay free (it is a scroll/`j`-like key elsewhere) while `ctrl+r` refreshes.
            if s.name == "r"
                && s.ctrl
                && self.dialogs.last().is_some_and(|d| d.purpose == super::health::PURPOSE)
            {
                self.refresh_health();
                return;
            }
            if s.name == "tab"
                && !s.ctrl
                && let Some(d) = self.dialogs.last_mut().filter(|d| d.purpose == "worktree-name" || d.purpose == "new-worktree")
                && let dialog::Body::Prompt(p) = &mut d.body
                && p.busy.is_none()
            {
                p.value = super::workspace::random_slug();
                p.cursor = p.value.len();
                self.dirty = true;
                return;
            }
            let kb = self.keybinds.clone();
            let outcome = {
                let d = self.dialogs.last_mut().unwrap();
                dialog::handle_key(d, &s, &kb)
            };
            if outcome != Outcome::None {
                self.dialog_outcome(outcome);
                return;
            }
        }
        // Plugin routes and a focused side panel own the keyboard (diff viewer bindings beat app.exit).
        let keyboard_owner = match self.route.clone() {
            Route::Plugin(name) => Some(name),
            _ if self.panel_has_focus() => self.active_panel().map(|p| p.name.clone()),
            _ => None,
        };
        if self.dialogs.is_empty()
            && let Some(name) = keyboard_owner
        {
            match name.as_str() {
                "diff" => match self.diff_key(&seq) {
                    Match::Full => {
                        self.pending_keys.clear();
                        self.pending_deadline = None;
                        return;
                    }
                    Match::Prefix => {
                        self.pending_keys = seq;
                        return;
                    }
                    Match::None => {
                        self.pending_keys.clear();
                        if s.name == "c" && s.ctrl {
                            self.close_diff();
                            return;
                        }
                    }
                },
                "stats" if s.name == "escape" => {
                    self.close_stats();
                    return;
                }
                _ => {}
            }
        }
        if self.pending_keys.is_empty() && self.dialogs.is_empty() && self.session_id().is_some() && self.composer_key(&s) {
            return;
        }
        if self.pending_keys.is_empty() && self.dialogs.is_empty() {
            // Autocomplete layer.
            if self.autocomplete.is_some() && self.autocomplete_key(&s) {
                return;
            }
            // Permission / form layers.
            if self.active_permission().is_some() && self.permission_key(&s) {
                return;
            }
            if self.active_form().is_some() && self.form_key(&s) {
                return;
            }
            if self.active_permission().is_none() && self.active_form().is_none() && self.location_missing().is_some() && self.location_missing_key(&s) {
                return;
            }
            // Shell mode inline keys.
            if self.editor.shell {
                if s.name == "escape" && !s.ctrl {
                    self.editor.shell = false;
                    return;
                }
                if (s.name == "c" && s.ctrl && self.editor.is_empty()) || (s.name == "backspace" && !s.ctrl && self.editor.cursor == 0) {
                    self.editor.shell = false;
                    return;
                }
            }
            if s.name == "!" && !self.editor.shell && self.editor.cursor == 0 && self.prompt_active() && s.is_char().is_some() {
                self.editor.shell = true;
                self.placeholder = rand::random_range(0..3);
                return;
            }
            // Narrow sidebar overlay.
            if (s.name == "escape" || (s.name == "c" && s.ctrl))
                && let Some(sid) = self.session_id().map(|x| x.to_string())
                && self.view_of(&sid).and_then(|v| v.sidebar_open) == Some(true)
                && self.size.0 <= 120
            {
                self.view_mut_of(&sid).sidebar_open = Some(false);
                return;
            }
        }
        // The fleet rail owns the keyboard while it is focused (`alt+r`): `j`/`k` move through the
        // chats instead of the prompt history. The key that focuses it also unfocuses it, so it
        // reaches `fleet_key` here and leaves; every other command keeps its own binding.
        if self.pending_keys.is_empty() && self.dialogs.is_empty() && self.fleet_key(&s) {
            return;
        }
        // Keybinding dispatch.
        let mut ids: Vec<&str> = GLOBAL.to_vec();
        if self.dialogs.is_empty() {
            ids.extend_from_slice(BASE);
            for i in 1..=10 {
                ids.push(Box::leak(format!("session.tab.select.{i}").into_boxed_str()));
            }
            for i in 1..=9 {
                ids.push(Box::leak(format!("session.quick_switch.{i}").into_boxed_str()));
            }
            if self.prompt_active() {
                ids.extend_from_slice(INPUT);
            }
        }
        let mut prefix = false;
        let kb = self.keybinds.clone();
        for id in ids {
            match kb.match_command(id, &seq) {
                Match::Full => {
                    if self.dispatch(id) {
                        self.pending_keys.clear();
                        self.pending_deadline = None;
                        return;
                    }
                }
                Match::Prefix => prefix = true,
                Match::None => {}
            }
        }
        if prefix {
            if self.pending_keys.is_empty() && kb.is_leader(&s) {
                // A huge `leader.timeout` from a hand-edited config never expires (instead of overflowing `Instant`).
                self.pending_deadline = Instant::now().checked_add(Duration::from_millis(kb.leader_timeout_ms));
            }
            self.pending_keys = seq;
            return;
        }
        // Sequence miss: clear and fall through (typed into the focused input).
        self.pending_keys.clear();
        self.pending_deadline = None;
        // The textarea's own bindings (`defaultTextareaKeyBindings`): Home and End move to the buffer's ends. In a
        // session they belong to `session.first`/`session.last`.
        if self.dialogs.is_empty()
            && self.session_id().is_none()
            && self.prompt_active()
            && matches!(s.name.as_str(), "home" | "end")
            && !(s.ctrl || s.shift || s.meta || s.super_ || s.hyper)
        {
            if s.name == "home" {
                self.editor.buffer_home();
            } else {
                self.editor.buffer_end();
            }
            self.dirty = true;
            return;
        }
        if let Some(c) = s.is_char() {
            if !self.dialogs.is_empty() {
                return;
            }
            if self.prompt_active() {
                self.editor.insert(&c.to_string());
                self.after_edit();
            }
        }
    }

    /// Run a keybinding-dispatched command; false means "not handled, continue".
    fn dispatch(&mut self, id: &str) -> bool {
        let w = self.prompt_width();
        if id.starts_with("input.") {
            if !self.prompt_active() {
                return false;
            }
            match id {
                "input.submit" => {
                    self.submit("steer");
                    return true;
                }
                "input.newline" => self.editor.insert("\n"),
                "input.move.left" => self.editor.left(),
                "input.move.right" => self.editor.right(),
                "input.move.up" => {
                    self.editor.up(w);
                }
                "input.move.down" => {
                    self.editor.down(w);
                }
                "input.line.home" | "input.visual.line.home" => self.editor.home(),
                "input.line.end" | "input.visual.line.end" => self.editor.end(),
                "input.buffer.home" => self.editor.buffer_home(),
                "input.buffer.end" => self.editor.buffer_end(),
                "input.delete.line" => self.editor.delete_line(),
                "input.delete.to.line.end" => self.editor.delete_to_line_end(),
                "input.delete.to.line.start" => self.editor.delete_to_line_start(),
                "input.backspace" => self.editor.backspace(),
                "input.delete" => self.editor.delete(),
                "input.undo" => self.editor.undo(),
                "input.redo" => self.editor.redo(),
                "input.word.forward" => self.editor.word_right(),
                "input.word.backward" => self.editor.word_left(),
                "input.delete.word.forward" => self.editor.delete_word_forward(),
                "input.delete.word.backward" => self.editor.delete_word_back(),
                _ => return false,
            }
            self.after_edit();
            return true;
        }
        match id {
            "prompt.history.previous" | "prompt.history.next" => {
                if !self.prompt_active() || self.autocomplete.is_some() {
                    return false;
                }
                let up = id.ends_with("previous");
                let (row, _) = self.editor.cursor_pos(w);
                let rows = self.editor.layout(w).len();
                if up {
                    if self.editor.cursor != 0 {
                        if row == 0 {
                            self.editor.buffer_home();
                        } else {
                            self.editor.up(w);
                        }
                        return true;
                    }
                } else if self.editor.cursor != self.editor.text.len() {
                    if row + 1 >= rows {
                        self.editor.buffer_end();
                    } else {
                        self.editor.down(w);
                    }
                    return true;
                }
                let text = self.editor.text.clone();
                let editor = &self.editor;
                match self.history.step(if up { -1 } else { 1 }, &text, || editor.info()) {
                    Some(p) => {
                        self.editor.set(&p);
                        if up {
                            self.editor.cursor = 0;
                        }
                        true
                    }
                    None => false,
                }
            }
            "prompt.clear" => {
                if self.editor.is_empty() || !self.prompt_active() {
                    return false;
                }
                self.run_command("prompt.clear", None)
            }
            "prompt.paste" => {
                if !self.prompt_active() {
                    return false;
                }
                self.run_command("prompt.paste", None)
            }
            "prompt.queue" | "prompt.editor" | "prompt.images.view" => {
                if !self.prompt_active() {
                    return false;
                }
                self.run_command(id, None)
            }
            "app.exit" => {
                if !self.editor.is_empty() && self.prompt_active() {
                    return false;
                }
                self.quit = true;
                true
            }
            "session.child.first" => {
                if self.session_id().is_none() || !self.prompt_active() {
                    return false;
                }
                self.run_command(id, None)
            }
            "session.first" | "session.last" => {
                if self.prompt_active() && !self.editor.is_empty() {
                    return false;
                }
                self.run_command(id, None)
            }
            "session.parent" => {
                if !self.prompt_active() || !self.editor.is_empty() {
                    return false;
                }
                self.run_command(id, None)
            }
            "session.redo" => {
                if self.session().is_none_or(|s| s.revert.is_none()) {
                    return false;
                }
                self.run_command(id, None)
            }
            "session.queued_prompts" => {
                if self.queued_prompts().is_empty() {
                    return false;
                }
                self.run_command(id, None)
            }
            "session.tab.next" | "session.tab.previous" | "session.tab.close" | "session.tab.reopen" | "session.tab.next_unread" | "session.tab.previous_unread" => {
                if !self.config.tabs_enabled() {
                    return false;
                }
                self.run_command(id, None)
            }
            _ if id.starts_with("session.tab.select.") => self.config.tabs_enabled() && self.run_command(id, None),
            _ if id.starts_with("session.quick_switch.") => !self.config.tabs_enabled() && self.run_command(id, None),
            _ => self.run_command(id, None),
        }
    }

    pub fn interrupt_key(&mut self) -> bool {
        if !self.running() || self.autocomplete.is_some() || !self.prompt_active() {
            return false;
        }
        if self.editor.shell {
            self.editor.shell = false;
            return true;
        }
        self.interrupt += 1;
        self.interrupt_at = Some(Instant::now());
        if self.interrupt >= 2 {
            self.interrupt = 0;
            if let Some(sid) = self.session_id().map(|s| s.to_string()) {
                let c = self.client.clone();
                self.call(async move { c.interrupt(&sid, true).await }, |_, _| {});
            }
        }
        true
    }

    pub fn scroll(&mut self, up: bool, amount: usize) {
        let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
        let slack = self.view_of(&sid).map(|v| v.nav_slack).unwrap_or(0);
        let max = self.transcript_lines.saturating_sub(self.transcript_rect.height as usize + slack);
        let v = self.view_mut_of(&sid);
        v.nav_slack = 0;
        if up {
            v.scroll_from_bottom = (v.scroll_from_bottom.saturating_add(amount)).min(max);
        } else {
            v.scroll_from_bottom = v.scroll_from_bottom.saturating_sub(amount);
        }
        let at_top = self.view_of(&sid).is_some_and(|v| v.scroll_from_bottom >= max);
        if up && at_top {
            self.fetch_older(&sid);
        }
        self.dirty = true;
    }

    /// One wheel tick on the transcript (OpenTUI `ScrollBox.scrollByWheel`): `scroll.speed` lines
    /// per tick, or the macOS-style acceleration with `scroll.acceleration`; fractions carry over
    /// to the next tick in the same direction.
    pub fn wheel_scroll(&mut self, up: bool) {
        let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
        let slack = self.view_of(&sid).map(|v| v.nav_slack).unwrap_or(0);
        let max = self.transcript_lines.saturating_sub(self.transcript_rect.height as usize + slack);
        let position = self.view_of(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
        if (up && position >= max) || (!up && position == 0) {
            // At the edge: nothing to scroll (the top still asks for older messages).
            self.scroll(up, 0);
            return;
        }
        let sign = if up { 1.0 } else { -1.0 };
        let speed = if self.config.scroll_acceleration() { self.wheel.tick(self.now()) } else { self.config.scroll_speed() };
        let mut remainder = self.wheel.remainder;
        if remainder * sign < 0.0 {
            remainder = 0.0;
        }
        remainder += sign * speed;
        let step = remainder.trunc();
        self.scroll(up, step.abs() as usize);
        let moved = self.view_of(&sid).map(|v| v.scroll_from_bottom.abs_diff(position)).unwrap_or(0);
        // An edge clamp keeps no remainder toward the edge it hit.
        self.wheel.remainder = if moved as f64 == step.abs() { remainder - step } else { 0.0 };
    }

    /// Scroll so transcript line `top` is at the viewport top (adds navigation slack).
    pub fn jump_to_line(&mut self, top: usize) {
        self.transcript_complete();
        let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
        let h = self.transcript_rect.height as usize;
        let slack_before = self.view_of(&sid).map(|v| v.nav_slack).unwrap_or(0);
        let lines = self.transcript_lines.saturating_sub(slack_before);
        let slack = (top + h).saturating_sub(lines);
        let total = lines + slack;
        let v = self.view_mut_of(&sid);
        v.nav_slack = slack;
        v.scroll_from_bottom = total.saturating_sub(h).saturating_sub(top);
        self.dirty = true;
    }

    pub(super) fn current_top(&self) -> usize {
        let Some(sid) = self.session_id() else { return 0 };
        let h = self.transcript_rect.height as usize;
        let from_bottom = self.view_of(sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
        self.transcript_lines.saturating_sub(h).saturating_sub(from_bottom)
    }

    /// Scroll so the line `d` lines above the end of the transcript is at the viewport top, without
    /// the line count (adds navigation slack like [`App::jump_to_line`]).
    fn jump_from_bottom(&mut self, d: usize) {
        let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
        let h = self.transcript_rect.height as usize;
        let slack = h.saturating_sub(d);
        let v = self.view_mut_of(&sid);
        v.nav_slack = slack;
        v.scroll_from_bottom = d + slack - h;
        self.dirty = true;
    }

    /// `session.message.*` navigation between message boundaries.
    pub fn navigate_message(&mut self, id: &str) -> bool {
        let user_only = id.contains(".user.") || id == "session.messages_last_user";
        // A long transcript may still be rendering above the window: look for the target from the
        // bottom first, rendering only as far up as it lies.
        if let Some(sid) = self.session_id().map(|s| s.to_string()) {
            let h = self.transcript_rect.height as usize;
            let (from_bottom, slack) = self.view_of(&sid).map(|v| (v.scroll_from_bottom, v.nav_slack)).unwrap_or((0, 0));
            // Lines from the viewport's top line to the end.
            let top = (from_bottom + h).saturating_sub(slack);
            let found = self.find_mark_from_bottom(|marks| {
                let mut wanted = marks.iter().filter(|(_, _, u)| !user_only || *u);
                match id {
                    "session.messages_last_user" => wanted.next().map(|(d, m, _)| Some((*d, m.clone()))),
                    _ if id.ends_with("next") => marks.iter().any(|(d, _, _)| *d >= top).then(|| {
                        wanted.filter(|(d, _, _)| *d < top).next_back().map(|(d, m, _)| (*d, m.clone()))
                    }),
                    _ => wanted.find(|(d, _, _)| *d > top).map(|(d, m, _)| Some((*d, m.clone()))),
                }
            });
            match found {
                Some(Some((d, mid))) => {
                    self.jump_from_bottom(d);
                    self.select_navigated_message(&mid);
                    return true;
                }
                Some(None) => {
                    let v = self.view_mut_of(&sid);
                    v.nav_slack = 0;
                    v.scroll_from_bottom = 0;
                    return false;
                }
                None => {}
            }
        }
        self.transcript_complete();
        let top = self.current_top();
        let marks: Vec<(usize, String)> = self.transcript_marks().iter().filter(|(_, _, u)| !user_only || *u).map(|(l, m, _)| (*l, m.clone())).collect();
        let target = match id {
            "session.messages_last_user" => marks.last().cloned(),
            _ if id.ends_with("next") => marks.iter().find(|(l, _)| *l > top).cloned(),
            _ => marks.iter().rev().find(|(l, _)| *l < top).cloned(),
        };
        match target {
            Some((t, mid)) => {
                self.jump_to_line(t);
                self.select_navigated_message(&mid);
                true
            }
            None => {
                if id.ends_with("next") {
                    if let Some(sid) = self.session_id().map(|s| s.to_string()) {
                        let v = self.view_mut_of(&sid);
                        v.nav_slack = 0;
                        v.scroll_from_bottom = 0;
                    }
                }
                false
            }
        }
    }

    /// A message navigation lands the message's first line on the transcript's top row, so select
    /// the message there: `y` then copies it without entering copy mode or dragging. The selection
    /// is bounded to the transcript pane, so the rows it spans never paint or copy the left rail.
    fn select_navigated_message(&mut self, id: &str) {
        let Some(span) = self.message_span(id).filter(|s| *s > 0) else { return };
        let r = self.transcript_rect;
        if r.height == 0 || r.width == 0 {
            return;
        }
        let last = (r.y as usize + span - 1).min(r.bottom().saturating_sub(1) as usize) as u16;
        self.selection = Some(super::selection::Selection {
            anchor: (r.x, r.y),
            focus: (r.right().saturating_sub(1), last),
            dragged: true,
            active: false,
            // The columns above already describe the transcript; the bounds keep the rows *between*
            // them there too. A rect that was never laid out is not a region, so it bounds nothing
            // (the guard above returns first, this states the intent for any future caller).
            bounds: (!r.is_empty()).then_some(r),
        });
        self.selection_from_nav = true;
        self.dirty = true;
    }

    /// Jump to a specific message (timeline / "Jump to").
    pub fn jump_to_message(&mut self, message: &str) {
        if let Some(d) = self.find_mark_from_bottom(|marks| marks.iter().find(|(_, m, _)| m == message).map(|(d, _, _)| *d)) {
            self.jump_from_bottom(d);
            return;
        }
        self.transcript_complete();
        if let Some((l, _, _)) = self.transcript_marks().iter().find(|(_, m, _)| m == message).cloned() {
            self.jump_to_line(l);
        }
    }

    // ---- paste -------------------------------------------------------------

    pub fn paste(&mut self, text: &str) {
        self.dirty = true;
        if let Some(d) = self.dialogs.last_mut() {
            dialog::paste(d, text);
            return;
        }
        if let Some(f) = self.form_ui.as_mut()
            && f.editing
        {
            f.text.push_str(text);
            return;
        }
        // A focused terminal pane is its own space: the paste is typed into the program, never into
        // the chat composer the pane sits beside. Same guard as `terminal_key`, so keys and paste
        // cannot disagree about who owns the input. `paste_files` is the composer's business: a path
        // pasted into a program stays a path, and the text is otherwise byte-faithful.
        if self.terminal_focused() {
            let normalized = crate::util::locale::strip_ansi(text).replace("\r\n", "\n").replace('\r', "\n");
            let Some(pty) = self.terminal_visible() else { return };
            let bracketed = self.terminal_states.get(&pty).is_some_and(|st| st.parser.screen().bracketed_paste());
            let payload = super::terminal::paste_payload(&normalized, bracketed);
            if let Some(st) = self.terminal_states.get_mut(&pty) {
                st.input(&payload);
            }
            return;
        }
        if !self.prompt_active() {
            return;
        }
        let normalized = crate::util::locale::strip_ansi(text).replace("\r\n", "\n").replace('\r', "\n");
        if self.paste_files(&normalized) {
            return;
        }
        let compact = self.config.prompt_paste() != "full";
        self.editor.paste(&normalized, compact);
        self.after_edit();
    }

    /// File-path paste: images/PDF become attachment chips, SVG becomes a pasted-text chip.
    fn paste_files(&mut self, text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            return false;
        }
        let candidates: Vec<String> = {
            let single = trimmed.trim_matches(|c| c == '\'' || c == '"').to_string();
            let single = single.strip_prefix("file://").map(|s| s.to_string()).unwrap_or(single).replace("\\ ", " ");
            if std::path::Path::new(&single).is_file() {
                vec![single]
            } else {
                let parts: Vec<String> = trimmed.split_whitespace().map(|s| s.trim_matches(|c| c == '\'' || c == '"').to_string()).collect();
                if parts.len() <= 32 && parts.iter().all(|p| std::path::Path::new(p).is_file()) { parts } else { vec![] }
            }
        };
        if candidates.is_empty() {
            return false;
        }
        let mut total = 0u64;
        let mut items = Vec::new();
        for p in &candidates {
            let ext = p.rsplit('.').next().unwrap_or("").to_lowercase();
            let mime = match ext.as_str() {
                "avif" => "image/avif",
                "gif" => "image/gif",
                "jpeg" | "jpg" => "image/jpeg",
                "png" => "image/png",
                "webp" => "image/webp",
                "pdf" => "application/pdf",
                "svg" => "image/svg+xml",
                _ => return false,
            };
            let Ok(bytes) = std::fs::read(p) else { return false };
            total += bytes.len() as u64;
            if total > 20 * 1024 * 1024 {
                return false;
            }
            items.push((p.clone(), mime, bytes));
        }
        use base64::Engine;
        for (p, mime, bytes) in items {
            let name = p.rsplit('/').next().unwrap_or(&p).to_string();
            if mime == "image/svg+xml" {
                let label = format!("[SVG: {name}]");
                self.editor.insert_chip(&label, ChipKind::Paste, json!({ "text": String::from_utf8_lossy(&bytes) }), true);
                continue;
            }
            let kind = if mime == "application/pdf" { "PDF" } else { "Image" };
            let label = self.editor.next_attachment_label(kind);
            let uri = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
            // `path` is the local file the attachment was read from; it stays in the TUI.
            let path = crate::util::paths::resolve(&p);
            self.editor.insert_chip(&label, ChipKind::Paste, json!({ "uri": uri, "name": name, "mime": mime, "path": path }), true);
        }
        true
    }

    // ---- autocomplete ------------------------------------------------------

    pub fn after_edit(&mut self) {
        self.dirty = true;
        if self.editor.shell {
            self.autocomplete = None;
            return;
        }
        let text = self.editor.text.clone();
        if self.dismissed_text.as_deref() == Some(text.as_str()) {
            return;
        }
        self.dismissed_text = None;
        let cursor = self.editor.cursor;
        let before = &text[..cursor];
        // /cd directory argument mode.
        if let Some(rest) = before.strip_prefix("/cd ") {
            let query = rest.to_string();
            self.open_autocomplete("directory", 4, &query);
            return;
        }
        if let Some(ac) = &self.autocomplete {
            let trig = ac.index;
            if cursor <= trig || text.get(trig..cursor).is_none_or(|s| s.contains(char::is_whitespace)) {
                self.autocomplete = None;
            }
        }
        if cursor == 0 {
            self.autocomplete = None;
            return;
        }
        // `/` trigger: only at the start of the prompt.
        if let Some(q) = before.strip_prefix('/')
            && !q.contains(char::is_whitespace)
            && !q.contains('/')
        {
            self.open_autocomplete("command", 0, q);
            return;
        }
        if let Some(i) = before.rfind('@') {
            let ok_start = i == 0 || before[..i].ends_with(char::is_whitespace);
            let q = &before[i + 1..];
            if ok_start && !q.contains(char::is_whitespace) {
                self.open_autocomplete("reference", i, &q.to_string());
                return;
            }
        }
        self.autocomplete = None;
    }

    fn open_autocomplete(&mut self, mode: &str, index: usize, query: &str) {
        let mut ac = Autocomplete { mode: mode.into(), index, query: query.into(), ..Default::default() };
        match mode {
            "command" => {
                if index == 0 {
                    ac.items = self.slash_items(query);
                }
            }
            "reference" => {
                ac.items = self.reference_items(query);
                ac.loading = true;
                let c = self.client.clone();
                // `parseFileLineRange`: `#` stays part of the path unless it introduces a valid line range.
                let (base, range) = crate::util::prompt_parse::parse_file_line_range(query);
                let dir = self.location_dir();
                let q = query.to_string();
                self.spawn(async move { c.file_find(&base, 20, Some(&dir)).await }, move |app, r| {
                    let dir = app.location_dir();
                    let Some(ac) = app.autocomplete.as_mut() else { return };
                    if ac.mode != "reference" || ac.query != q {
                        return;
                    }
                    ac.loading = false;
                    match r {
                        Ok(entries) => {
                            use crate::util::prompt_parse::{line_range_query, with_line_range};
                            for e in entries {
                                if ac.items.len() >= 10 {
                                    break;
                                }
                                let directory = e.kind == "directory";
                                // `createFilePart`: only files take the range, in the name and as `?start=&end=`.
                                let range = range.filter(|_| !directory);
                                let filename = range.map(|r| with_line_range(&e.path, r)).unwrap_or_else(|| e.path.clone());
                                let mut uri = format!("file://{}/{}", dir.trim_end_matches('/'), e.path);
                                if let Some(r) = range {
                                    uri.push_str(&line_range_query(r));
                                }
                                ac.items.push(AcItem {
                                    display: if directory { format!("{}/", e.path) } else { filename.clone() },
                                    value: filename.clone(),
                                    kind: "file".into(),
                                    directory,
                                    data: json!({ "uri": uri, "name": filename }),
                                    path: Some(e.path.clone()),
                                    ..Default::default()
                                });
                            }
                        }
                        Err(_) => ac.error = true,
                    }
                    app.dirty = true;
                });
            }
            "directory" => {
                ac.loading = true;
                let c = self.client.clone();
                let dir = self.location_dir();
                let q = query.to_string();
                let (parent, _) = split_dir_query(&q);
                let path = if parent.starts_with('~') {
                    format!("{}{}", rally_util::global::os_home().to_string_lossy(), &parent[1..])
                } else {
                    parent.clone()
                };
                // Recent directories show at once, in MRU order; the filesystem listing follows.
                let recents = self.recent_dirs.entries.clone();
                ac.items = recent_directory_items(&recents, &q, &dir);
                let listed_dir = dir.clone();
                self.spawn(async move { c.file_list(if path.is_empty() { None } else { Some(&path) }, Some(&dir)).await }, move |app, r| {
                    let Some(ac) = app.autocomplete.as_mut() else { return };
                    if ac.mode != "directory" || ac.query != q {
                        return;
                    }
                    ac.loading = false;
                    match r {
                        Ok((_, entries)) => {
                            let entries: Vec<String> = entries.into_iter().filter(|e| e.kind == "directory").map(|e| e.path).collect();
                            ac.items = directory_rows(&recents, &q, &listed_dir, &listed_dir, &entries);
                        }
                        Err(_) => ac.error = true,
                    }
                    app.dirty = true;
                });
            }
            _ => {}
        }
        self.autocomplete = Some(ac);
    }

    fn slash_items(&self, query: &str) -> Vec<AcItem> {
        // One row per command: the canonical slash name. Aliases stay invocable (typed text is matched
        // against them in `submit`/`autocomplete_select`) and still *find* their command below, but they
        // do not get their own row — `/project` must not show up next to `/open`.
        let commands = self.commands();
        let mut items: Vec<AcItem> = Vec::new();
        for c in &commands {
            let Some(name) = c.slash else { continue };
            items.push(AcItem {
                display: format!("/{name}"),
                description: Some(c.description.clone().unwrap_or_else(|| c.title.clone())),
                value: c.id.clone(),
                kind: if c.args { "command-args".into() } else { "command".into() },
                data: json!({ "name": name }),
                ..Default::default()
            });
        }
        for c in self.loc().and_then(|l| l.commands.clone()).unwrap_or_default() {
            items.push(AcItem { display: format!("/{}", c.name), description: c.description.clone(), value: c.name.clone(), kind: "server".into(), data: json!({ "name": c.name }), ..Default::default() });
        }
        items.sort_by(|a, b| a.display.cmp(&b.display));
        let max = items.iter().map(|i| crate::util::locale::width(&i.display)).max().unwrap_or(0);
        for i in items.iter_mut() {
            i.display = format!("{:<w$}", i.display, w = max + 2);
        }
        if query.is_empty() {
            return items;
        }
        // Aliases by command id, so a typed alias still scores its command's row.
        let aliases: std::collections::HashMap<&str, &[&'static str]> = commands.iter().filter_map(|c| c.slash.map(|_| (c.id.as_str(), c.aliases.as_slice()))).collect();
        let mut scored: Vec<(f64, AcItem)> = items
            .into_iter()
            .filter_map(|i| {
                // Best score over the canonical name and every alias.
                let d = std::iter::once(i.display.trim().trim_start_matches('/'))
                    .chain(aliases.get(i.value.as_str()).into_iter().flat_map(|a| a.iter().copied()))
                    .filter_map(|h| dialog::fuzzy(query, h))
                    .reduce(f64::max);
                let s = i.description.as_deref().and_then(|x| dialog::fuzzy(query, x));
                let best = d.unwrap_or(0.0).max(s.unwrap_or(0.0) * 0.5);
                if d.is_none() && s.is_none() {
                    return None;
                }
                // A prefix match on the name (or an alias) ranks first.
                let q = query.to_lowercase();
                let prefix = i.display.trim().to_lowercase().starts_with(&format!("/{q}"))
                    || aliases.get(i.value.as_str()).is_some_and(|a| a.iter().any(|n| n.to_lowercase().starts_with(&q)));
                let bonus = if prefix { 2.0 } else { 1.0 };
                Some((best * bonus, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().take(10).map(|(_, i)| i).collect()
    }

    fn reference_items(&self, query: &str) -> Vec<AcItem> {
        let mut items = Vec::new();
        let loc = self.loc();
        for s in loc.and_then(|l| l.skills.clone()).unwrap_or_default() {
            items.push(AcItem { display: format!("@{}", s.id), description: s.description.clone(), label: Some("skill".into()), value: s.id.clone(), kind: "skill".into(), data: json!({ "id": s.id, "name": s.name }), ..Default::default() });
        }
        for r in loc.and_then(|l| l.references.clone()).unwrap_or_default().into_iter().filter(|r| !r.hidden) {
            items.push(AcItem {
                display: format!("@{}", r.name),
                description: Some(r.description.clone().unwrap_or(r.path.clone())),
                label: Some("reference".into()),
                value: r.name.clone(),
                kind: "reference".into(),
                data: json!({ "uri": format!("file://{}", r.path), "name": r.name }),
                ..Default::default()
            });
        }
        for a in self.all_agents().into_iter().filter(|a| !a.hidden && a.mode != "primary") {
            items.push(AcItem { display: format!("@{}", a.id), label: Some("agent".into()), value: a.id.clone(), kind: "agent".into(), data: json!({ "name": a.id }), ..Default::default() });
        }
        if query.is_empty() {
            return items;
        }
        let stripped = crate::util::prompt_parse::strip_file_line_range(query);
        let mut scored: Vec<(f64, AcItem)> = items
            .into_iter()
            .filter_map(|i| {
                let s = dialog::fuzzy(&stripped, &crate::util::prompt_parse::strip_file_line_range(i.value.trim_end()))?;
                if s < 0.5 {
                    return None;
                }
                let bonus = if i.display.starts_with(&format!("@{query}")) { 2.0 } else { 1.0 };
                Some((s * bonus, i))
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        scored.into_iter().take(10).map(|(_, i)| i).collect()
    }

    fn autocomplete_key(&mut self, s: &Stroke) -> bool {
        let kb = self.keybinds.clone();
        let is = |id: &str| kb.match_command(id, std::slice::from_ref(s)) == Match::Full;
        let n = self.autocomplete.as_ref().map(|a| a.items.len()).unwrap_or(0);
        if is("prompt.autocomplete.prev") {
            if let Some(a) = self.autocomplete.as_mut()
                && n > 0
            {
                a.selected = (a.selected + n - 1) % n;
                a.armed = None;
            }
            return true;
        }
        if is("prompt.autocomplete.next") {
            if let Some(a) = self.autocomplete.as_mut()
                && n > 0
            {
                a.selected = (a.selected + 1) % n;
                a.armed = None;
            }
            return true;
        }
        if is("prompt.autocomplete.hide") {
            self.dismissed_text = Some(self.editor.text.clone());
            self.autocomplete = None;
            return true;
        }
        if is("prompt.clear") {
            let ac = self.autocomplete.take().unwrap();
            if ac.mode == "command" {
                let end = self.editor.cursor;
                self.editor.delete_range(ac.index, end);
            }
            self.dismissed_text = Some(self.editor.text.clone());
            return true;
        }
        if is("prompt.autocomplete.select") {
            self.autocomplete_select(false);
            return true;
        }
        if is("prompt.autocomplete.complete") {
            self.autocomplete_select(true);
            return true;
        }
        if s.name == "d" && s.ctrl {
            return true;
        }
        if is("prompt.queue") {
            let is_server = self.autocomplete.as_ref().and_then(|a| a.items.get(a.selected)).is_some_and(|i| i.kind == "server");
            if is_server {
                self.autocomplete_select(false);
                self.submit("queue");
            }
            return true;
        }
        false
    }

    fn autocomplete_select(&mut self, complete: bool) {
        let Some(ac) = self.autocomplete.clone() else { return };
        let Some(item) = ac.items.get(ac.selected).cloned() else {
            self.autocomplete = None;
            return;
        };
        let cursor = self.editor.cursor;
        match ac.mode.as_str() {
            "command" => {
                self.autocomplete = None;
                self.editor.delete_range(ac.index, cursor);
                let name = item.data.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                if item.kind == "command" {
                    self.run_command(&item.value, None);
                } else {
                    let end = self.editor.cursor;
                    self.editor.replace_range(0, end, &format!("/{name} "));
                    self.dismissed_text = Some(self.editor.text.clone());
                }
            }
            "directory" => {
                self.editor.replace_range(4, cursor, &item.value);
                if complete && item.directory {
                    self.after_edit();
                } else {
                    self.autocomplete = None;
                    self.dismissed_text = Some(self.editor.text.clone());
                }
            }
            _ => {
                if complete && item.directory {
                    self.editor.replace_range(ac.index, cursor, &format!("@{}", item.display));
                    self.after_edit();
                    return;
                }
                self.autocomplete = None;
                self.editor.delete_range(ac.index, cursor);
                let (kind, text) = match item.kind.as_str() {
                    "skill" => {
                        if self.editor.chips.iter().any(|c| c.kind == ChipKind::Skill && c.data.get("id") == item.data.get("id")) {
                            return;
                        }
                        (ChipKind::Skill, format!("@{}", item.value))
                    }
                    "agent" => (ChipKind::Agent, format!("@{}", item.value)),
                    _ => (ChipKind::File, format!("@{}", item.value)),
                };
                if kind == ChipKind::File
                    && let Some(path) = &item.path
                {
                    crate::state::frecency_touch(&crate::util::paths::state_dir().join("frecency.jsonl"), path);
                }
                self.editor.insert_chip(&text, kind, item.data.clone(), true);
            }
        }
        self.dirty = true;
    }

    // ---- submission --------------------------------------------------------

    pub fn submit(&mut self, delivery: &str) {
        if self.autocomplete.is_some() {
            return;
        }
        let text = self.editor.text.clone();
        let trimmed = text.trim().to_string();
        let shell = self.editor.shell;
        let sid = self.session_id().map(|s| s.to_string());
        if trimmed.is_empty() {
            if sid.is_none() || shell || delivery == "queue" {
                return;
            }
            // Empty Enter steers the first queued prompt.
            if let (Some(s), Some(q)) = (sid.clone(), self.queued_prompts().first().cloned()) {
                let c = self.client.clone();
                self.call(async move { c.inbox_update(&s, &q.id, "steer").await }, |_, _| {});
            }
            return;
        }
        if matches!(trimmed.as_str(), "exit" | "quit" | ":q") {
            if delivery == "queue" {
                self.toast(Toast::new("warning", "This prompt cannot be queued"));
                return;
            }
            self.quit = true;
            return;
        }
        let input_text = self.editor.input_text();
        // Argument slash commands.
        if let Some(rest) = trimmed.strip_prefix('/') {
            let (name, args) = rest.split_once(' ').map(|(a, b)| (a.to_string(), Some(b.to_string()))).unwrap_or((rest.to_string(), None));
            if let Some(c) = self.commands().into_iter().find(|c| c.args && (c.slash == Some(name.as_str()) || c.aliases.contains(&name.as_str()))) {
                if delivery == "queue" {
                    self.toast(Toast::new("warning", "This prompt cannot be queued"));
                    return;
                }
                self.history.reset();
                self.editor.clear();
                self.run_command(&c.id, Some(args.unwrap_or_default()));
                return;
            }
        }
        if shell && delivery == "queue" {
            self.toast(Toast::new("warning", "This prompt cannot be queued"));
            return;
        }
        let Some(agent) = self.current_agent() else {
            self.toast(Toast::new("warning", "Connect an integration to send prompts").duration(3000));
            return;
        };
        let model = self.current_model();
        if model.is_none() && !shell {
            // `promptModelWarning`: with nothing connected, the integration list opens too.
            self.toast(Toast::new("warning", "Connect an integration to send prompts").duration(3000));
            if !self.has_connected_provider() {
                self.open_integrations(false, None, false);
            }
            return;
        }
        if let Some(m) = &model
            && !shell
            && !self.model_valid(m)
        {
            self.toast(Toast::new("warning", format!("{}/{} is not available in this session's location", m.provider_id, m.id)).title("Model unavailable"));
            return;
        }
        let mut entry = self.editor.info();
        entry.mode = Some(if shell { "shell".into() } else { "normal".into() });
        let (files, agents, skills) = self.editor.api_parts();
        let files = crate::util::paths::prompt_files_for_server(files, self.on_this_machine());
        self.history.append(entry);
        self.editor = crate::ui::prompt::Editor::new();
        self.autocomplete = None;
        // `session.submit_scroll: "keep"` (2.2.7) leaves the transcript where it is.
        if let Some(s) = sid.clone()
            && !self.config.submit_keeps_scroll()
        {
            self.view_mut_of(&s).scroll_from_bottom = 0;
        }
        let variant = self.current_variant();
        let model_ref = model.map(|mut m| {
            m.variant = variant.clone();
            m
        });
        // Create the session first when on home.
        let (sid, created) = match sid {
            Some(s) => (s, false),
            None => {
                let id = crate::util::session_id();
                let location = LocationRef { directory: self.location_dir(), workspace_id: None };
                self.store.admit_session(&id, location.clone(), Some(agent.id.clone()), model_ref.clone());
                (id, true)
            }
        };
        let c = self.client.clone();
        let agent_id = agent.id.clone();
        let session_agent = self.store.session(&sid).and_then(|s| s.agent.clone());
        let session_model = self.store.session(&sid).and_then(|s| s.model.clone());
        let env = self.opts.environment.clone();
        let dir = self.location_dir();
        // A model switch is persisted on the server's session row, so it follows the last PC that
        // touched the chat. For a session on another machine the choice stays here instead: the
        // picker already wrote it to `model_selection` (`set_model`), and `current_model` reads that
        // key first, so the turn still uses what this PC chose. A remote chat whose server-side
        // model differs must not be rewritten from this machine — even when the server has a model
        // it could fall back on, re-picking costs one keystroke and is not ours to persist.
        let persist_model = self.on_this_machine();
        // Server command?
        let server_cmd = trimmed.strip_prefix('/').and_then(|r| {
            let name = r.split_whitespace().next().unwrap_or("");
            self.loc().and_then(|l| l.commands.clone()).unwrap_or_default().into_iter().find(|c| c.name == name).map(|c| (c.name, r[name.len()..].trim().to_string()))
        });
        let msg_id = crate::util::message_id();
        if !shell && server_cmd.is_none() {
            self.store.admit_prompt_files(&sid, &msg_id, &input_text, json!(agents), &files, delivery);
        }
        self.turn_begin(&sid);
        // The peer that will run this turn needs this machine's provider key *before* it admits
        // the turn (see the await below). Resolved here because the async block cannot borrow
        // `self`; `None` leaves the prompt path byte-for-byte unchanged.
        let turn = self.turn_offer();
        let delivery = delivery.to_string();
        let sid2 = sid.clone();
        let sid_nav = sid.clone();
        let mid2 = msg_id.clone();
        let revert = self.store.session(&sid).and_then(|s| s.revert.clone()).is_some();
        let model2 = model_ref.clone();
        // The failure toast's title follows the step that failed (`newSession.recover`, `fail`, `attempt`).
        let phase = std::sync::Arc::new(std::sync::Mutex::new("Failed to send prompt"));
        let phase2 = phase.clone();
        let set = move |title: &'static str| *phase2.lock().unwrap() = title;
        self.spawn(
            async move {
                if created {
                    set("Creating a session failed");
                    let mut body = json!({ "id": sid2, "agent": agent_id, "location": { "directory": dir } });
                    // Same rule as the switch below: a session on another machine must not be
                    // pinned to this PC's model. The model the caller picked reaches that turn
                    // through the turn offer (`chat.turn`), not through this machine's row.
                    if let Some(m) = &model2
                        && persist_model
                    {
                        body["model"] = serde_json::to_value(m)?;
                    }
                    c.session_create(body).await?;
                    set("Failed to set up session");
                    if !env.is_empty() {
                        c.environment(&sid2, serde_json::to_value(&env)?).await?;
                    }
                }
                if shell {
                    if !created {
                        set("Failed to run shell command");
                    }
                    c.shell(&sid2, &input_text).await?;
                    return Ok(());
                }
                if !created {
                    set(if server_cmd.is_some() { "Failed to run command" } else { "Failed to prepare session" });
                }
                if session_agent.as_deref() != Some(agent_id.as_str()) && !created {
                    c.switch_agent(&sid2, &agent_id).await?;
                }
                if let Some(m) = &model2
                    && persist_model
                    && session_model.as_ref() != Some(m)
                    && !created
                {
                    c.switch_model(&sid2, m).await.map_err(|e| anyhow::anyhow!("Failed to switch model: {}", crate::api::error_message(&e)))?;
                }
                if let Some((name, args)) = server_cmd {
                    let mut body = json!({ "name": name, "text": args, "delivery": delivery });
                    if !files.is_empty() {
                        body["files"] = json!(files);
                    }
                    if !agents.is_empty() {
                        body["agents"] = json!(agents);
                    }
                    if !skills.is_empty() {
                        body["skills"] = json!(skills);
                    }
                    c.command(&sid2, body).await?;
                    return Ok(());
                }
                if revert {
                    if !created {
                        set("Failed to commit revert");
                    }
                    c.revert_commit(&sid2).await?;
                }
                if !created {
                    set("Failed to send prompt");
                }
                let mut body = json!({ "id": mid2, "text": input_text, "delivery": delivery });
                if !files.is_empty() {
                    body["files"] = json!(files);
                }
                if !agents.is_empty() {
                    body["agents"] = json!(agents);
                }
                if !skills.is_empty() {
                    body["skills"] = json!(skills);
                }
                // Ordering, not decoration: the prompt goes over the HTTP proxy while the offer
                // goes over the relay, and the two transports do not order against each other.
                // If the peer admits the turn before the offer lands it runs on its own config and
                // the feature silently does nothing — so the offer is awaited to completion first.
                // A failure is ignored: a peer that has not opted in must not block local work.
                if let Some((hook, machine, model)) = &turn {
                    let _ = hook.offer(machine, &sid2, model).await;
                }
                c.prompt(&sid2, body).await?;
                Ok(())
            },
            move |app, r| {
                app.turn_acked(&sid, r.is_ok(), shell);
                if let Err(e) = r {
                    app.store.rollback_prompt(&sid, &msg_id);
                    if created && app.store.outbox.remove(&sid) {
                        app.store.remove_session(&sid);
                        if app.session_id() == Some(sid.as_str()) {
                            app.navigate(Route::Home);
                        }
                    }
                    let title = *phase.lock().unwrap();
                    app.toast(Toast::new("error", crate::api::error_message(&e)).title(title));
                }
            },
        );
        if let Some(m) = &model_ref {
            self.models.add_recent(&m.provider_id, &m.id);
        }
        if created {
            self.navigate(self.session_route(sid_nav));
        }
    }

    // ---- dialogs -----------------------------------------------------------

    pub fn close_dialog(&mut self) {
        if let Some(d) = self.dialogs.pop() {
            if d.purpose == "theme"
                && let Some(initial) = self.theme_preview_initial.take()
            {
                self.set_theme(&initial, false);
            }
            if d.purpose == "go-connect" {
                self.go_connect_closed(&d);
            }
            if d.purpose == "voice" {
                // The voice picker is the owner of its background job: closing it
                // cancels a running model check/download and lets it clean up.
                self.voice_settings_closed();
            }
        }
        self.dirty = true;
    }

    pub fn dialog_outcome(&mut self, o: Outcome) {
        let Some(d) = self.dialogs.last().cloned() else { return };
        let purpose = d.purpose.clone();
        if purpose == "integration" && self.integration_outcome(&o) {
            return;
        }
        match o {
            Outcome::None | Outcome::Handled => {}
            Outcome::Back if purpose == "open-worktrees" => {
                self.dialogs.clear();
                self.open_open_dialog();
            }
            Outcome::Close | Outcome::Back => self.close_dialog(),
            Outcome::Filter(f) => {
                if purpose == "session" {
                    self.session_filter_changed(&f);
                }
                if purpose == "open" {
                    self.open_filter_changed(&f);
                }
                if purpose == "palette"
                    && let Some(sel) = self.dialogs.last_mut().and_then(|d| d.sel())
                {
                    for o in sel.options.iter_mut() {
                        if o.value.starts_with("setting:") {
                            o.disabled = f.is_empty();
                        }
                        if o.value.starts_with("suggested:") {
                            o.disabled = !f.is_empty();
                        }
                    }
                }
                if purpose == "model"
                    && let Some(sel) = self.dialogs.last_mut().and_then(|d| d.sel())
                {
                    // Favorites and Recent sections only show without a search; the full list then holds them.
                    let sectioned: Vec<String> = sel.options.iter().filter_map(|o| o.value.strip_prefix("section:").map(|v| v.to_string())).collect();
                    for o in sel.options.iter_mut() {
                        if o.value.starts_with("section:") {
                            o.disabled = !f.is_empty();
                        } else if sectioned.contains(&o.value) {
                            o.disabled = f.is_empty();
                        }
                    }
                    sel.focus_current_option();
                }
                if purpose == "theme" {
                    let first = self.dialogs.last_mut().and_then(|d| d.sel()).and_then(|s| s.selected_value());
                    match (f.is_empty(), first) {
                        (true, _) => {
                            if let Some(i) = self.theme_preview_initial.clone() {
                                self.set_theme(&i, false);
                            }
                        }
                        (false, Some(v)) => {
                            self.set_theme(&v, false);
                        }
                        _ => {}
                    }
                }
            }
            Outcome::Moved(v) => {
                if purpose == "timeline" {
                    self.jump_to_message(&v);
                }
                if purpose == "theme" {
                    self.set_theme(&v, false);
                }
                if let Some(sel) = self.dialogs.last_mut().and_then(|d| d.sel()) {
                    // Any cursor move cancels a pending delete confirmation.
                    for o in sel.options.iter_mut() {
                        o.bg = None;
                        o.fg = None;
                    }
                }
                if purpose == "session" || purpose == "stash" {
                    self.reset_confirm();
                }
                if purpose == "session" {
                    self.refresh_session_list();
                }
                if purpose == "plugins" {
                    self.plugins_moved(&v);
                }
                if purpose == "worktrees"
                    && let Some(d) = self.dialogs.last_mut()
                    && let Some(armed) = d.data.get("armed").and_then(|a| a.as_str()).map(|s| s.to_string())
                {
                    if let Some(o) = d.data.as_object_mut() {
                        o.remove("armed");
                    }
                    if let Some(sel) = d.sel()
                        && let Some(o) = sel.options.iter_mut().find(|o| o.value == armed)
                    {
                        o.title = crate::util::locale::abbreviate_home(&armed[2..]);
                    }
                }
            }
            Outcome::Select(v) => self.dialog_select(&purpose, &v, &d),
            Outcome::Submit(text) => self.dialog_submit(&purpose, &text, &d),
            Outcome::Confirm(yes) if purpose == "worktree-force" => {
                self.close_dialog();
                if yes {
                    let project = d.data.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
                    let dir = d.data.get("dir").and_then(|i| i.as_str()).unwrap_or("").to_string();
                    let c = self.client.clone();
                    let p = project.clone();
                    self.spawn(async move { c.worktree_remove(&p, &dir, true).await }, move |app, r| match r {
                        Ok(_) => {
                            if app.dialogs.last().is_some_and(|d| d.purpose == "worktrees") {
                                app.worktree_action("dialog.move_session.refresh", None);
                            }
                        }
                        Err(e) => app.toast(Toast::new("error", crate::api::error_message(&e)).title("Failed to delete worktree")),
                    });
                }
            }
            Outcome::Confirm(yes) if purpose == super::factory::FACTORY_INTERRUPT_PURPOSE => {
                self.close_dialog();
                if yes {
                    let sid = d.data.get("session").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    if !sid.is_empty() {
                        let c = self.client.clone();
                        self.call(
                            async move { c.interrupt(&sid, false).await },
                            |app, _| app.info("Child interrupted"),
                        );
                    }
                }
            }
            Outcome::Confirm(yes) if purpose == "voice-confirm" => self.voice_confirm(yes, &d.data),
            Outcome::Confirm(_) => self.close_dialog(),
            Outcome::Action(id, v) => self.dialog_action(&purpose, &id, v),
            Outcome::Key(k) => self.dialog_key(&purpose, &k, &d),
        }
        self.dirty = true;
    }

    /// Purpose-specific keys of text dialogs (`Outcome::Key`).
    fn dialog_key(&mut self, purpose: &str, key: &str, d: &dialog::Dialog) {
        match (purpose, key) {
            ("export-result", "return") => self.close_dialog(),
            (super::update::PURPOSE, _) => self.update_dialog_key(key),
            ("execute", "c") => self.execute_copy("code"),
            (super::goal::PURPOSE, _) => {
                let sid = d.data.as_str().unwrap_or("").to_string();
                self.goal_key(key, &sid);
            }
            ("plugin-error", "c" | "i") => self.error_details_key(key),
            ("execute", "o") => self.execute_copy("output"),
            ("go-connect", "o" | "c") => self.go_connect_key(key),
            ("debug", "return") => {
                let text = d.data.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string();
                crate::clipboard::write(&text);
                self.toast(Toast::new("info", "Debug info copied to clipboard"));
                let entries: Vec<(String, String)> = d
                    .data
                    .get("entries")
                    .and_then(|e| e.as_array())
                    .map(|a| a.iter().filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str()?.to_string()))).collect())
                    .unwrap_or_default();
                let entries: Vec<(&str, String)> = entries.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                let body = super::commands::debug_dialog(self, &entries, true);
                if let Some(top) = self.dialogs.last_mut().filter(|x| x.purpose == "debug") {
                    top.body = Body::Text(Box::new(body));
                }
            }
            ("btw-answer", "c") => {
                let answer = d.data.get("answer").and_then(|t| t.as_str()).unwrap_or("").to_string();
                let question = d.data.get("question").and_then(|t| t.as_str()).unwrap_or("").to_string();
                crate::clipboard::write(&answer);
                let scroll = match &d.body {
                    Body::Text(td) => td.scroll,
                    _ => 0,
                };
                let mut nd = super::commands::btw_answer(self, &question, &answer, true);
                if let Some(td) = nd.text_body() {
                    td.scroll = scroll;
                }
                if let Some(top) = self.dialogs.last_mut().filter(|x| x.purpose == "btw-answer") {
                    *top = nd;
                }
            }
            _ => {}
        }
    }

    fn reset_confirm(&mut self) {
        if let Some(d) = self.dialogs.last_mut() {
            d.data = Value::Null;
        }
    }

    fn dialog_select(&mut self, purpose: &str, v: &str, d: &dialog::Dialog) {
        match purpose {
            super::fleet::ENV_PICKER_PURPOSE => self.env_picker_select(v),
            super::import::PURPOSE => self.import_selected(v),
            super::usage::PURPOSE => self.open_usage_provider(v),
            super::usage::MODEL_PURPOSE => self.open_usage_model(v),
            "plugins" => self.plugins_select(v),
            "palette" => {
                self.dialogs.clear();
                if let Some(path) = v.strip_prefix("setting:") {
                    let p = path.to_string();
                    self.open_settings(Some(&p));
                    return;
                }
                let id = v.strip_prefix("suggested:").unwrap_or(v).to_string();
                self.run_command(&id, None);
            }
            "agent" => {
                self.dialogs.clear();
                self.set_agent(v);
            }
            "variant" => {
                self.dialogs.clear();
                if let Some(mut m) = self.current_model() {
                    self.models.set_variant(&format!("{}/{}", m.provider_id, m.id), Some(v));
                    m.variant = if v == "default" { None } else { Some(v.into()) };
                    self.set_model(m, false);
                }
            }
            "speed" => {
                self.dialogs.clear();
                self.set_speed((v != super::speed::STANDARD).then_some(v));
            }
            "model" => {
                self.dialogs.clear();
                if let Some((p, m)) = v.strip_prefix("section:").unwrap_or(v).split_once('/') {
                    let mref = ModelRef { provider_id: p.into(), id: m.into(), variant: None };
                    self.set_model(mref, true);
                    let info = self.current_model_info();
                    if let Some(info) = info
                        && !info.variants.is_empty()
                        && self.current_variant().is_none_or(|cv| !info.variants.iter().any(|x| x.id == cv))
                    {
                        self.run_command("variant.list", None);
                    }
                }
            }
            "theme" => {
                self.theme_preview_initial = None;
                self.dialogs.clear();
                self.set_theme(v, true);
            }
            "settings" => self.change_setting(v, 1),
            "voice" => self.voice_dialog_select(v),
            "voice-model" => self.voice_model_dialog_select(v, &d.data),
            "session" | "navigate" => {
                self.dialogs.clear();
                self.navigate(self.session_route(v.to_string()));
            }
            "timeline" => {
                self.jump_to_message(v);
                let mut opts = Vec::new();
                for (t, val, desc) in [("Jump to", "jump", "view message in session"), ("Revert", "revert", "undo messages and file changes"), ("Copy", "copy", "message text to clipboard"), ("Fork", "fork", "create a new session")] {
                    opts.push(dialog::Opt::new(t, val).desc(desc));
                }
                let mut nd = dialog::Dialog::select("message", dialog::Select::new("Message Actions", opts), dialog::Size::Medium);
                nd.data = json!(v);
                self.open_dialog(nd);
            }
            "message" => {
                let mid = d.data.as_str().unwrap_or("").to_string();
                let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
                let msg = self.store.messages(&sid).iter().find(|m| m.id == mid).cloned();
                self.dialogs.clear();
                match v {
                    "jump" => self.jump_to_message(&mid),
                    "copy" => {
                        if let Some(m) = msg {
                            self.copy(m.text_str(), "Message copied to clipboard!");
                        }
                    }
                    "fork" => self.open_fork(Some(mid)),
                    "revert" => self.revert_message(&sid, &mid),
                    _ => {}
                }
            }
            "fork" => {
                let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
                self.fork(&sid, if v == "full" { None } else { Some(v.to_string()) });
            }
            "pending" => {
                let mid = d.data.as_str().unwrap_or("").to_string();
                let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
                self.dialogs.clear();
                let c = self.client.clone();
                if v == "queue" {
                    self.call(async move { c.inbox_update(&sid, &mid, "queue").await }, |_, _| {});
                } else {
                    self.call(async move { c.inbox_cancel(&sid, &mid).await }, |_, _| {});
                }
            }
            "skill" => {
                self.dialogs.clear();
                let skills = self.loc().and_then(|l| l.skills.clone()).unwrap_or_default();
                if let Some(s) = skills.iter().find(|s| s.id == v)
                    && !self.editor.chips.iter().any(|c| c.kind == ChipKind::Skill && c.data.get("id").and_then(|x| x.as_str()) == Some(v))
                {
                    self.editor.insert_chip(&format!("@{}", s.id), ChipKind::Skill, json!({ "id": s.id, "name": s.name }), true);
                }
            }
            "stash" => {
                self.dialogs.clear();
                if let Ok(i) = v.parse::<usize>()
                    && let Some(e) = self.stash.remove(i)
                {
                    self.history.reset();
                    self.editor.set(&e.prompt);
                }
            }
            "queued" => {
                self.dialogs.clear();
                let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
                let id = v.to_string();
                let c = self.client.clone();
                self.call(async move { c.inbox_update(&sid, &id, "steer").await }, |_, _| {});
            }
            "mcp" => {
                self.mcp_sign_in(v);
            }
            super::integration::SESSION_ACCOUNT => self.session_account_chosen(v),
            "diff-source" => self.diff_source_selected(v),
            "terminal" => {
                self.dialogs.clear();
                let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
                self.terminal_open = true;
                if v == "new" {
                    self.new_terminal(&sid);
                } else {
                    self.select_terminal(&sid, Some(v));
                }
            }
            "diff-base" => self.diff_base_selected(v),
            "open" | "open-worktrees" => self.open_selected(v),
            "worktrees" => {
                let dir = v.get(2..).unwrap_or("").to_string();
                self.dialogs.clear();
                match self.session_id().map(|s| s.to_string()) {
                    Some(sid) => self.move_session(&sid, &dir),
                    None => self.set_home_location(&dir),
                }
            }
            _ => self.close_dialog(),
        }
    }

    fn dialog_submit(&mut self, purpose: &str, text: &str, d: &dialog::Dialog) {
        match purpose {
            "rename" => {
                let sid = d.data.as_str().unwrap_or("").to_string();
                self.dialogs.clear();
                if !text.trim().is_empty() {
                    self.rename(&sid, text.trim());
                }
            }
            "btw" => {
                self.dialogs.clear();
                let sid = d.data.as_str().unwrap_or("").to_string();
                if !text.trim().is_empty() {
                    self.run_command_args_btw(&sid, text);
                }
            }
            super::factory::FACTORY_SEND_PURPOSE => {
                self.close_dialog();
                let text = text.trim();
                let sid = d.data.get("session").and_then(|s| s.as_str()).unwrap_or("").to_string();
                if text.is_empty() || sid.is_empty() {
                    return;
                }
                let body = serde_json::json!({ "id": crate::util::message_id(), "text": text, "delivery": "steer" });
                let c = self.client.clone();
                self.call(
                    async move { c.prompt(&sid, body).await.map(|_| ()) },
                    |app, _| app.info("Message sent to child"),
                );
            }
            "new-worktree" | "worktree-name" => {
                let project = d.data.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
                let then_move = purpose == "worktree-name" && self.session_id().is_some();
                self.create_worktree(text, &project, then_move);
            }
            _ => self.close_dialog(),
        }
    }

    fn run_command_args_btw(&mut self, _sid: &str, text: &str) {
        self.run_command("session.aside", Some(text.to_string()));
    }

    fn dialog_action(&mut self, purpose: &str, id: &str, v: Option<String>) {
        match (purpose, id) {
            // The voice settings list: left/right step the focused setting and persist it.
            ("voice", _) => self.voice_dialog_action(id, v),
            // `j`/`k` are hidden actions on the environment picker so they move its list without
            // changing the global select bindings (which would break searching in other dialogs).
            (super::fleet::ENV_PICKER_PURPOSE, "key:j") => {
                if let Some(sel) = self.dialogs.last_mut().and_then(|d| d.sel()) {
                    sel.move_by(1);
                }
            }
            (super::fleet::ENV_PICKER_PURPOSE, "key:k") => {
                if let Some(sel) = self.dialogs.last_mut().and_then(|d| d.sel()) {
                    sel.move_by(-1);
                }
            }
            (super::usage::PURPOSE, id) if id == "refresh" || id.starts_with("range:") || id.starts_with("metric:") || id.starts_with("by:") || id.starts_with("row:") => self.usage_view_action(id),
            ("go-upsell", _) => self.go_upsell_action(id),
            ("plugins", _) => self.plugins_action(id, v),
            ("open", "key:right") => {
                if let Some(v) = v {
                    self.open_project_worktrees(&v);
                }
            }
            ("open-worktrees", "key:left") => {
                self.dialogs.clear();
                self.open_open_dialog();
            }
            ("open-worktrees", "key:ctrl+n") => self.open_new_worktree_prompt(),
            ("session", "key:ctrl+a") => self.toggle_session_scope(),
            (super::import::PURPOSE, "key:ctrl+r") => self.open_import_dialog(),
            ("worktrees", _) => self.worktree_action(id, v),
            ("model", "model.dialog.favorite") => {
                if let Some((p, m)) = v.as_deref().map(|v| v.strip_prefix("section:").unwrap_or(v)).and_then(|v| v.split_once('/')) {
                    let fav = self.models.is_favorite(p, m);
                    self.models.set_favorite(p, m, !fav);
                    let provider = self.dialogs.last().and_then(|d| d.data.get("provider").and_then(|p| p.as_str()).map(|p| p.to_string()));
                    let priority: Vec<String> = self.dialogs.last().and_then(|d| serde_json::from_value(d.data["priority"].clone()).ok()).unwrap_or_default();
                    let (filter, selected) = self.dialogs.last_mut().and_then(|d| d.sel()).map(|s| (s.filter.clone(), s.selected_value())).unwrap_or_default();
                    self.model_dialog(provider, priority);
                    if let Some(sel) = self.dialogs.last_mut().and_then(|d| d.sel()) {
                        if !filter.is_empty() {
                            sel.set_filter(filter.clone());
                        }
                        if let Some(v) = selected
                            && let Some(i) = sel.visible().iter().position(|i| sel.options[*i].value == v)
                        {
                            sel.selected = i;
                        }
                    }
                    if !filter.is_empty() {
                        self.dialog_outcome(Outcome::Filter(filter));
                    }
                }
            }
            ("model", "model.dialog.provider") => {
                self.run_command("provider.connect", None);
            }
            ("session", "session.pin.toggle") => {
                if let Some(v) = v {
                    self.pins.toggle(&v);
                }
            }
            ("session", "session.rename") => {
                if let Some(v) = v {
                    let title = self.store.session(&v).map(|s| s.display_title()).unwrap_or_default();
                    let mut d = dialog::Dialog::new("rename", Body::Prompt(dialog::PromptDialog::new("Rename session", "Session title", &title)));
                    d.data = json!(v);
                    self.open_dialog(d);
                }
            }
            ("session", "session.delete") | ("stash", "stash.delete") => {
                let Some(v) = v else { return };
                let key = self.keybinds.shortcut(id);
                let armed = self.dialogs.last().map(|d| d.data.as_str() == Some(v.as_str())).unwrap_or(false);
                if !armed && purpose == "session" {
                    if let Some(d) = self.dialogs.last_mut() {
                        d.data = json!(v);
                    }
                    self.refresh_session_list();
                    return;
                }
                if !armed {
                    let t = self.theme().clone();
                    if let Some(d) = self.dialogs.last_mut() {
                        d.data = json!(v);
                        if let Some(sel) = d.sel()
                            && let Some(o) = sel.options.iter_mut().find(|o| o.value == v)
                        {
                            o.title = format!("Press {key} again to confirm");
                            o.bg = Some(t.dialog().background.action.destructive.focused);
                            o.fg = Some(t.dialog().text.action.destructive.focused);
                        }
                    }
                    return;
                }
                if purpose == "stash" {
                    if let Ok(i) = v.parse::<usize>() {
                        self.stash.remove(i);
                    }
                    self.run_command("prompt.stash.list", None);
                    return;
                }
                let c = self.client.clone();
                let id2 = v.clone();
                self.spawn(async move { c.session_delete(&id2).await }, move |app, r| match r {
                    Ok(_) => {
                        app.store.remove_session(&v);
                        // The id belongs to the focused machine: only its tab goes.
                        let key = app.host.key();
                        app.tabs.retain(|t| t.host.key() != key || t.id != v);
                        app.save_tabs();
                        app.session_list_removed(&v);
                    }
                    Err(e) => {
                        if let Some(d) = app.dialogs.last_mut().filter(|d| d.purpose == "session") {
                            d.data = Value::Null;
                        }
                        app.refresh_session_list();
                        app.toast(Toast::new("error", format!("Failed to delete session: {}", crate::api::error_message(&e))).duration(5000));
                    }
                });
            }
            ("queued", "queued_prompt.delete") => {
                let (Some(sid), Some(v)) = (self.session_id().map(|s| s.to_string()), v) else { return };
                let c = self.client.clone();
                self.call(async move { c.inbox_cancel(&sid, &v).await }, |app, _| app.close_dialog());
            }
            ("queued", "queued_prompt.undo") => {
                if let Some(v) = v {
                    self.undo_queued(&v);
                }
            }
            ("mcp", "dialog.mcp.toggle") => {
                let Some(name) = v else { return };
                if self.mcp_sign_in(&name) {
                    return;
                }
                let connected = self.loc().and_then(|l| l.mcp.clone()).unwrap_or_default().iter().any(|s| s.name == name && s.status.status == "connected");
                let c = self.client.clone();
                let dir = self.location_dir();
                self.call(async move { c.mcp_connect(&name, !connected, Some(&dir)).await }, |app, _| {
                    let d = app.location_dir();
                    app.fetch_catalog(&d, crate::store::Catalog::Mcp);
                });
            }
            ("export", "copy") | ("export", "export") => {
                let opts = match self.dialogs.last().map(|d| &d.body) {
                    Some(Body::Export(e)) => e.clone(),
                    _ => return,
                };
                self.export_session(opts, id == "copy");
            }
            ("settings", "key:left") => {
                if let Some(v) = v {
                    self.change_setting(&v, -1);
                }
            }
            ("settings", "key:right") => {
                if let Some(v) = v {
                    self.change_setting(&v, 1);
                }
            }
            _ => {}
        }
    }

    // ---- permission --------------------------------------------------------

    fn permission_key(&mut self, s: &Stroke) -> bool {
        let Some(req) = self.active_permission() else { return false };
        let ui = self.permission_ui.get_or_insert_with(|| PermissionUi { id: req.id.clone(), ..Default::default() });
        if ui.id != req.id {
            *ui = PermissionUi { id: req.id.clone(), ..Default::default() };
        }
        let options: Vec<&str> = if req.save.as_ref().is_some_and(|s| !s.is_empty()) { vec!["once", "always", "reject"] } else { vec!["once", "reject"] };
        let kb = self.keybinds.clone();
        if ui.rejecting {
            match s.name.as_str() {
                "return" if !s.shift && !s.meta => {
                    let msg = ui.reject_text.trim().to_string();
                    self.reply_permission(&req, "reject", if msg.is_empty() { None } else { Some(msg) });
                }
                "escape" => ui.rejecting = false,
                "c" if s.ctrl => {
                    if ui.reject_text.is_empty() {
                        ui.rejecting = false;
                    } else {
                        ui.reject_text.clear();
                    }
                }
                "backspace" => {
                    ui.reject_text.pop();
                }
                _ => {
                    if let Some(c) = s.is_char() {
                        ui.reject_text.push(c);
                    }
                }
            }
            return true;
        }
        let n = options.len();
        match s.name.as_str() {
            "left" | "h" if !s.ctrl => ui.selected = (ui.selected + n - 1) % n,
            "right" | "l" if !s.ctrl => ui.selected = (ui.selected + 1) % n,
            "return" => {
                let choice = options[ui.selected.min(n - 1)];
                self.permission_choose(&req, choice);
            }
            _ if kb.match_command("permission.prompt.fullscreen", std::slice::from_ref(s)) == Match::Full => ui.expanded = !ui.expanded,
            // Ctrl+D keeps rejecting here as it always did: this is a modal action, kept
            // independently of the prompt-level voice binding (app.exit no longer carries
            // ctrl+d there), and a custom `app.exit` binding is still accepted.
            _ if s.name == "escape" || s == &Stroke::ctrl("d") || kb.match_command("app.exit", std::slice::from_ref(s)) == Match::Full => {
                if ui.expanded {
                    ui.expanded = false;
                } else {
                    self.permission_choose(&req, "reject");
                }
            }
            _ => return false,
        }
        true
    }

    pub fn permission_choose(&mut self, req: &PermissionRequest, choice: &str) {
        let child = self.store.session(&req.session_id).is_some_and(|s| s.parent_id.is_some());
        if choice == "reject" && child {
            if let Some(ui) = self.permission_ui.as_mut() {
                ui.rejecting = true;
            }
            return;
        }
        self.reply_permission(req, choice, None);
    }

    fn reply_permission(&mut self, req: &PermissionRequest, decision: &str, message: Option<String>) {
        let c = self.client.clone();
        let sid = req.session_id.clone();
        let rid = req.id.clone();
        let d = decision.to_string();
        if let Some(list) = self.store.permissions.get_mut(&sid) {
            list.retain(|p| p.id != rid);
        }
        self.permission_ui = None;
        self.call(async move { c.permission_reply(&sid, &rid, &d, message.as_deref()).await }, |_, _| {});
    }

    // ---- forms -------------------------------------------------------------

    pub fn form_state(&mut self) -> Option<(FormInfo, Option<LocationRef>, Vec<Value>)> {
        let (form, loc) = self.active_form()?;
        let ui = self.form_ui.get_or_insert_with(|| FormUi { id: form.id.clone(), answers: F::initial(&form.fields), ..Default::default() });
        if ui.id != form.id {
            *ui = FormUi { id: form.id.clone(), answers: F::initial(&form.fields), ..Default::default() };
        }
        let fields = F::visible(&form.fields, &ui.answers);
        Some((form, loc, fields))
    }

    fn form_key(&mut self, s: &Stroke) -> bool {
        let Some((form, loc, fields)) = self.form_state() else { return false };
        let single = fields.len() == 1 && (F::kind(&fields[0]) == "boolean" || (F::kind(&fields[0]) == "string" && F::options(&fields[0]).is_some()));
        let tabs = if single { 1 } else { fields.len() + 1 };
        let ui = self.form_ui.as_mut().unwrap();
        let tab = ui.tab.min(tabs - 1);
        let field = fields.get(tab).cloned();
        let review = field.is_none();
        let kb = self.keybinds.clone();
        // Ctrl+D still leaves a form: a modal action kept independently of the
        // prompt-level voice binding, and a custom `app.exit` binding is accepted too.
        let exit = s == &Stroke::ctrl("d") || kb.match_command("app.exit", std::slice::from_ref(s)) == Match::Full;
        // Editing a textual field or custom answer.
        let textual = field.as_ref().is_some_and(F::textual);
        if textual || ui.editing {
            let f = field.clone().unwrap();
            match s.name.as_str() {
                "tab" => {
                    let commit = commit_text(&f, &ui.text);
                    match commit {
                        Err(e) if !s.shift => ui.error = Some(e),
                        r => {
                            if let Ok(v) = r {
                                set_answer(ui, &f, v);
                            }
                            ui.error = None;
                            ui.editing = false;
                            ui.tab = if s.shift { (tab + tabs - 1) % tabs } else { (tab + 1) % tabs };
                            load_text(ui, fields.get(ui.tab));
                        }
                    }
                    return true;
                }
                "return" if !s.shift && !s.meta => {
                    match commit_text(&f, &ui.text) {
                        Ok(v) => {
                            set_answer(ui, &f, v);
                            ui.error = None;
                            ui.editing = false;
                            if single {
                                self.form_submit(&form, loc.as_ref());
                            } else if F::kind(&f) != "multiselect" {
                                ui.tab = (tab + 1) % tabs;
                                load_text(ui, fields.get(ui.tab));
                            }
                        }
                        Err(e) => ui.error = Some(e),
                    }
                    return true;
                }
                "escape" => {
                    if ui.editing {
                        ui.editing = false;
                    } else {
                        self.form_cancel(&form, loc.as_ref());
                    }
                    return true;
                }
                "c" if s.ctrl => {
                    if !ui.text.is_empty() {
                        ui.text.clear();
                    } else if ui.editing {
                        ui.editing = false;
                    } else {
                        self.form_cancel(&form, loc.as_ref());
                    }
                    return true;
                }
                "backspace" => {
                    ui.text.pop();
                    return true;
                }
                "up" if ui.editing => {
                    ui.editing = false;
                    ui.row = ui.row.saturating_sub(1);
                    return true;
                }
                _ => {
                    if let Some(c) = s.is_char() {
                        ui.text.push(c);
                        return true;
                    }
                    return exit;
                }
            }
        }
        if review {
            match s.name.as_str() {
                "return" => self.form_submit(&form, loc.as_ref()),
                "up" | "k" => ui.review_scroll = ui.review_scroll.saturating_sub(1),
                "down" | "j" => ui.review_scroll += 1,
                "left" | "h" => ui.tab = (tab + tabs - 1) % tabs,
                "right" | "l" | "tab" => ui.tab = if s.shift { (tab + tabs - 1) % tabs } else { (tab + 1) % tabs },
                "escape" => self.form_cancel(&form, loc.as_ref()),
                _ if exit => self.form_cancel(&form, loc.as_ref()),
                _ => return false,
            }
            return true;
        }
        let f = field.unwrap();
        if F::kind(&f) == "external" {
            match s.name.as_str() {
                "return" => {
                    let url = f.get("url").and_then(|u| u.as_str()).unwrap_or("").to_string();
                    let k = F::key(&f);
                    if ui.acknowledged.contains(&k) {
                        ui.tab = (tab + 1) % tabs;
                    } else {
                        super::commands::open_url(&url);
                        ui.acknowledged.insert(k);
                    }
                }
                "c" => {
                    let url = f.get("url").and_then(|u| u.as_str()).unwrap_or("").to_string();
                    self.copy(&url, "Copied URL to clipboard");
                }
                "escape" => self.form_cancel(&form, loc.as_ref()),
                "tab" | "right" | "l" => ui.tab = if s.shift { (tab + tabs - 1) % tabs } else { (tab + 1) % tabs },
                "left" | "h" => ui.tab = (tab + tabs - 1) % tabs,
                _ => return exit,
            }
            return true;
        }
        let rows = F::rows(&f);
        let custom = F::custom(&f);
        let count = rows.len() + usize::from(custom);
        let multi = F::kind(&f) == "multiselect";
        let activate = |ui: &mut FormUi, row: usize| -> bool {
            if row < rows.len() {
                let v = rows[row].0.clone();
                if multi {
                    let mut cur: Vec<Value> = ui.answers.get(&F::key(&f)).and_then(|a| a.as_array().cloned()).unwrap_or_default();
                    match cur.iter().position(|x| *x == v) {
                        Some(i) => {
                            cur.remove(i);
                        }
                        None => cur.push(v),
                    }
                    ui.answers.insert(F::key(&f), Value::Array(cur));
                    false
                } else {
                    ui.answers.insert(F::key(&f), v);
                    true
                }
            } else {
                ui.editing = true;
                ui.text.clear();
                false
            }
        };
        match s.name.as_str() {
            "left" | "h" if !s.ctrl => ui.tab = (tab + tabs - 1) % tabs,
            "right" | "l" if !s.ctrl => ui.tab = (tab + 1) % tabs,
            "tab" => ui.tab = if s.shift { (tab + tabs - 1) % tabs } else { (tab + 1) % tabs },
            "up" | "k" => ui.row = (ui.row + count.max(1) - 1) % count.max(1),
            "down" | "j" => ui.row = (ui.row + 1) % count.max(1),
            "space" if multi => {
                activate(ui, ui.row);
            }
            "return" => {
                let row = ui.row;
                if activate(ui, row) {
                    if single {
                        self.form_submit(&form, loc.as_ref());
                    } else {
                        ui.tab = (tab + 1) % tabs;
                        ui.row = 0;
                    }
                }
            }
            "escape" => self.form_cancel(&form, loc.as_ref()),
            n if n.len() == 1 && n.chars().next().unwrap().is_ascii_digit() && n != "0" => {
                let i = n.parse::<usize>().unwrap() - 1;
                if i < count.min(9) {
                    ui.row = i;
                    if activate(ui, i) {
                        if single {
                            self.form_submit(&form, loc.as_ref());
                        } else {
                            ui.tab = (tab + 1) % tabs;
                            ui.row = 0;
                        }
                    }
                }
            }
            _ => {
                if exit {
                    self.form_cancel(&form, loc.as_ref());
                    return true;
                }
                if custom && ui.row == rows.len()
                    && let Some(c) = s.is_char()
                {
                    ui.editing = true;
                    ui.text.push(c);
                    return true;
                }
                return false;
            }
        }
        true
    }

    fn form_submit(&mut self, form: &FormInfo, loc: Option<&LocationRef>) {
        let Some(ui) = self.form_ui.clone() else { return };
        let fields = F::visible(&form.fields, &ui.answers);
        for f in &fields {
            if F::kind(f) == "external" {
                if !ui.acknowledged.contains(&F::key(f)) {
                    if let Some(u) = self.form_ui.as_mut() {
                        u.error = Some(format!("External action must be acknowledged: {}", F::label(f)));
                    }
                    return;
                }
                continue;
            }
            if let Some(e) = F::validate(f, ui.answers.get(&F::key(f))) {
                if let Some(u) = self.form_ui.as_mut() {
                    u.error = Some(e);
                }
                return;
            }
        }
        let mut answer = serde_json::Map::new();
        for f in &fields {
            if let Some(v) = ui.answers.get(&F::key(f)) {
                answer.insert(F::key(f), v.clone());
            }
        }
        let c = self.client.clone();
        let sid = form.session_id.clone();
        let fid = form.id.clone();
        let dir = loc.map(|l| l.directory.clone());
        self.store.remove_form(&sid, &fid);
        self.form_ui = None;
        self.call(async move { c.form_reply(&sid, &fid, Value::Object(answer), dir.as_deref()).await }, |_, _| {});
    }

    /// `DialogButtons` `onActive`: the top dialog's button `i` becomes the active one.
    fn dialog_button_hover(&mut self, i: usize) {
        match self.dialogs.last_mut().map(|d| &mut d.body) {
            Some(Body::Confirm { confirm, .. }) => *confirm = i == 1,
            Some(Body::Text(td)) => {
                if let Some(b) = td.buttons.as_mut().filter(|b| i < b.labels.len()) {
                    b.active = i;
                }
            }
            _ => return,
        }
        self.dirty = true;
    }

    fn form_cancel(&mut self, form: &FormInfo, loc: Option<&LocationRef>) {
        let c = self.client.clone();
        let sid = form.session_id.clone();
        let fid = form.id.clone();
        let dir = loc.map(|l| l.directory.clone());
        self.store.remove_form(&sid, &fid);
        self.form_ui = None;
        self.call(async move { c.form_cancel(&sid, &fid, dir.as_deref()).await }, |_, _| {});
    }

    // ---- mouse -------------------------------------------------------------

    pub fn on_mouse(&mut self, m: MouseEvent) {
        if self.dialogs.is_empty() && self.tab_mouse(m.kind, m.column, m.row) {
            return;
        }
        if self.dialogs.is_empty() && (self.terminal_dock_visible() || (self.active_panel().is_some() && !self.panel_fullscreen())) && self.pane_mouse(m) {
            return;
        }
        match m.kind {
            // `DialogButtons`: hovering a button makes it the active one.
            MouseEventKind::Moved if !self.dialogs.is_empty() => {
                let (x, y) = (m.column, m.row);
                let hit = self.dialog_hits.iter().find(|(r, _)| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height).map(|(_, h)| h.clone());
                if let Some(DialogHit::Button(i)) = hit {
                    self.dialog_button_hover(i);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => self.selection_down(m.column, m.row),
            MouseEventKind::Drag(MouseButton::Left) => {
                self.selection_drag(m.column, m.row);
            }
            MouseEventKind::Down(MouseButton::Right) => {
                self.selection_right_down();
            }
            MouseEventKind::Up(MouseButton::Left) if self.selection_up(m.column, m.row) => {}
            MouseEventKind::ScrollUp => {
                if let Some(d) = self.dialogs.last_mut().and_then(|d| d.sel()) {
                    d.move_by(-1);
                } else {
                    self.wheel_scroll(true);
                }
            }
            MouseEventKind::ScrollDown => {
                if let Some(d) = self.dialogs.last_mut().and_then(|d| d.sel()) {
                    d.move_by(1);
                } else {
                    self.wheel_scroll(false);
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let (x, y) = (m.column, m.row);
                let inside = |r: &ratatui::layout::Rect| x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height;
                // `plainClick`: modified clicks are left to the terminal.
                let plain = m.modifiers.intersection(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT).is_empty();
                if !self.dialogs.is_empty() {
                    let hit = self.dialog_hits.iter().find(|(r, _)| inside(r)).map(|(_, h)| h.clone());
                    match hit {
                        Some(DialogHit::SessionLink(id)) => {
                            if plain {
                                self.open_session_link(&id);
                            }
                        }
                        // The header's `esc` while typing a choice goes back to the answers.
                        Some(DialogHit::Close) if matches!(self.dialogs.last().map(|d| &d.body), Some(Body::Choice(c)) if c.editing) => {
                            self.dialog_outcome(Outcome::Close);
                        }
                        Some(DialogHit::Close) | Some(DialogHit::Ok) => self.close_dialog(),
                        Some(DialogHit::Option(i)) if matches!(self.dialogs.last().map(|d| &d.body), Some(Body::Choice(_))) => {
                            let r = match self.dialogs.last_mut().map(|d| &mut d.body) {
                                Some(Body::Choice(c)) => c.select(i),
                                _ => crate::ui::choice::ChoiceKey::None,
                            };
                            if let crate::ui::choice::ChoiceKey::Submit(v) = r {
                                self.dialog_outcome(Outcome::Submit(serde_json::to_string(&v).unwrap_or_default()));
                            }
                        }
                        Some(DialogHit::Option(i)) => {
                            let v = self.dialogs.last_mut().and_then(|d| d.sel()).and_then(|s| {
                                s.move_to(i);
                                s.selected_value()
                            });
                            if let Some(v) = v {
                                self.dialog_outcome(Outcome::Select(v));
                            }
                        }
                        Some(DialogHit::Action(a)) => {
                            let v = self.dialogs.last_mut().and_then(|d| d.sel()).and_then(|s| s.selected_value());
                            self.dialog_outcome(Outcome::Action(a, v));
                        }
                        Some(DialogHit::Confirm(_)) => self.close_dialog(),
                        Some(DialogHit::Button(i)) => {
                            self.dialog_button_hover(i);
                            if matches!(self.dialogs.last().map(|d| &d.body), Some(Body::Confirm { .. })) {
                                self.dialog_outcome(Outcome::Confirm(i == 1));
                            } else if self.dialogs.last().is_some_and(|d| d.purpose == super::update::PURPOSE) {
                                self.update_button(i);
                            }
                        }
                        None => {
                            if self.dialog_rect.is_some_and(|r| !inside(&r)) {
                                self.close_dialog();
                            }
                        }
                    }
                    self.dirty = true;
                    return;
                }
                let hit = self.hits.iter().find(|(r, _)| inside(r)).map(|(_, c)| c.clone());
                match hit {
                    Some(Click::SessionLink(_)) if !plain => {}
                    Some(c) => self.on_click(c),
                    None => {}
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn pane_mouse(&mut self, m: MouseEvent) -> bool {
        let r = self.terminal_rect;
        let (x, y) = (m.column, m.row);
        let in_term = x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        let on_handle = x + 1 == r.x && y >= r.y && y < r.bottom();
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) if on_handle => {
                self.resizing = Some(super::tabs::Resizing::Pane);
                return true;
            }
            MouseEventKind::Drag(MouseButton::Left) if self.resizing == Some(super::tabs::Resizing::Pane) => {
                let w = self.size.0.saturating_sub(x + 1);
                self.pane_pref = Some(w.max(1));
                self.dirty = true;
                return true;
            }
            MouseEventKind::Up(MouseButton::Left) if self.resizing == Some(super::tabs::Resizing::Pane) => {
                self.resizing = None;
                let w = self.pane_pref;
                self.keyed.update("layout", move |v| {
                    if !v.is_object() {
                        *v = serde_json::json!({});
                    }
                    v["paneWidth"] = serde_json::json!(w);
                });
                return true;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if in_term && self.active_panel().is_none() {
                    // Clicking a split pane focuses THAT pane (a divider click focuses
                    // the nearest one); typing/copy then obey it alone.
                    if let Some(sid) = self.session_id().map(|x| x.to_string()) {
                        self.ensure_terminal_layout(&sid);
                        let leaf = self
                            .terminal_pane_rects
                            .iter()
                            .find(|(_, r)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom())
                            .map(|(id, _)| id.clone())
                            .or_else(|| {
                                self.terminal_pane_rects
                                    .iter()
                                    .min_by_key(|(_, r)| {
                                        let cx = r.x as i32 + r.width as i32 / 2;
                                        let cy = r.y as i32 + r.height as i32 / 2;
                                        (cx - x as i32).abs() + (cy - y as i32).abs()
                                    })
                                    .map(|(id, _)| id.clone())
                            });
                        match leaf {
                            Some(leaf) => {
                                self.focus_terminal_leaf(&sid, &leaf);
                            }
                            None => self.right_focus = true,
                        }
                    } else {
                        self.right_focus = true;
                    }
                } else {
                    self.right_focus = in_term;
                }
                self.dirty = true;
                // Focus follows the click, then the click itself falls
                // through to selection: a drag anchored in a terminal pane
                // selects (and copies) that pane's text only, a drag in the
                // chat selects chat only. Returning true here used to
                // swallow the button-down and make terminal copy impossible.
                return false;
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown if in_term && self.active_panel().is_none() => {
                // Wheel over a pane scrolls THAT pane's scrollback (hovered, focus
                // unchanged), never the chat or a neighbouring pane. On a divider it
                // scrolls the focused pane.
                let hovered = self
                    .terminal_pane_rects
                    .iter()
                    .find(|(_, r)| x >= r.x && x < r.right() && y >= r.y && y < r.bottom())
                    .map(|(id, _)| id.clone())
                    .or_else(|| self.terminal_visible());
                if let Some(p) = hovered
                    && let Some(st) = self.terminal_states.get_mut(&p)
                {
                    st.scroll_by(if m.kind == MouseEventKind::ScrollUp { 3 } else { -3 });
                }
                self.dirty = true;
                return true;
            }
            _ => {}
        }
        false
    }

    /// The `/btw` answer follows its session links' labels (and loads the sessions it mentions).
    pub(super) fn refresh_btw_links(&mut self) {
        let mut wanted: Vec<String> = Vec::new();
        for i in 0..self.dialogs.len() {
            let d = &self.dialogs[i];
            if d.purpose != "btw-answer" {
                continue;
            }
            let used: Vec<(String, Option<String>)> = serde_json::from_value(d.data["links"].clone()).unwrap_or_default();
            wanted.extend(used.iter().filter(|(_, l)| l.is_none()).map(|(id, _)| id.clone()));
            if used.iter().all(|(id, label)| self.session_link_label(id) == *label) {
                continue;
            }
            let field = |k: &str| d.data.get(k).and_then(|t| t.as_str()).unwrap_or("").to_string();
            let (question, answer) = (field("question"), field("answer"));
            let copied = d.data.get("copied").and_then(|c| c.as_bool()).unwrap_or(false);
            let scroll = match &d.body {
                Body::Text(td) => td.scroll,
                _ => 0,
            };
            let mut nd = super::commands::btw_answer(self, &question, &answer, copied);
            if let Some(td) = nd.text_body() {
                td.scroll = scroll;
            }
            self.dialogs[i] = nd;
            self.dirty = true;
        }
        self.lookup_session_links(&wanted);
    }

    /// A session link was clicked: close any dialogs and open the session.
    pub fn open_session_link(&mut self, id: &str) {
        while !self.dialogs.is_empty() {
            self.close_dialog();
        }
        self.navigate(self.session_route(id.to_string()));
    }

    pub fn on_click(&mut self, c: Click) {
        if let Click::SessionLink(id) = &c {
            let id = id.clone();
            self.open_session_link(&id);
            return;
        }
        if matches!(&c, Click::Custom(x) if x == super::view::TOAST_CLICK) {
            let action = self.toast.take().and_then(|t| t.action);
            if !self.toast_queue.is_empty() {
                let next = self.toast_queue.remove(0);
                self.toast(next);
            }
            if let Some((_, command)) = action {
                self.run_command(&command, None);
            }
            self.dirty = true;
            return;
        }
        if let Click::Custom(x) = &c
            && let Some(url) = x.strip_prefix("open-url:")
        {
            let _ = super::integration::open_url(url);
            return;
        }
        if let Click::Custom(x) = &c
            && x.starts_with("diff.")
        {
            let x = x.clone();
            self.diff_click(&x);
            return;
        }
        if let Click::Custom(x) = &c
            && let Some(what) = x.strip_prefix("onboarding:")
        {
            let what = what.to_string();
            self.onboarding_click(&what);
            return;
        }
        if let Click::Custom(x) = &c
            && let Some(tab) = x.strip_prefix(super::view::LIVE_CLICK)
        {
            let tab = tab.to_string();
            self.run_command("session.child.first", Some(tab));
            return;
        }
        if let Click::Custom(x) = &c
            && let Some(tab) = x.strip_prefix(super::composer::TAB_CLICK)
        {
            let tab = tab.to_string();
            self.composer_tab_click(&tab);
            return;
        }
        if matches!(&c, Click::Custom(x) if x == super::goal::CLICK) {
            self.goal_click();
            return;
        }
        if matches!(&c, Click::Custom(x) if x == "location.move") {
            self.recover_location();
            return;
        }
        if matches!(&c, Click::Custom(x) if x == super::sidebar_todo::TOGGLE) {
            self.toggle_sidebar_todo();
            return;
        }
        let Some(sid) = self.session_id().map(|s| s.to_string()) else {
            if let Click::Custom(x) = c {
                self.run_command(&x, None);
            }
            return;
        };
        let toggle = |app: &mut App, key: String, default: bool| {
            let v = app.view_mut_of(&sid);
            let cur = v.expanded.get(&key).copied().unwrap_or(default);
            v.expanded.insert(key, !cur);
        };
        match c {
            Click::ToggleGroup(id) => {
                let default = self.config.verbosity() == "high" && (id.contains("\"exploration\"") || id.contains("\"instructions\""));
                toggle(self, id, default);
            }
            Click::ToggleTool(id) => toggle(self, id, false),
            Click::ToggleError(id) => toggle(self, format!("error:{id}"), false),
            Click::ToggleThinking(id) => toggle(self, id, false),
            Click::OpenMessage(id) => {
                let opts = [("Jump to", "jump", "view message in session"), ("Revert", "revert", "undo messages and file changes"), ("Copy", "copy", "message text to clipboard"), ("Fork", "fork", "create a new session")]
                    .iter()
                    .map(|(t, v, d)| dialog::Opt::new(*t, *v).desc(*d))
                    .collect();
                let mut d = dialog::Dialog::select("message", dialog::Select::new("Message Actions", opts), dialog::Size::Medium);
                d.data = json!(id);
                self.open_dialog(d);
            }
            Click::PendingSteer(id) => {
                let opts = vec![dialog::Opt::new("Move to queue", "queue"), dialog::Opt::new("Delete", "cancel")];
                let mut d = dialog::Dialog::select("pending", dialog::Select::new("Pending steer", opts), dialog::Size::Medium);
                d.data = json!(id);
                self.open_dialog(d);
            }
            Click::Navigate(id) => self.navigate(self.session_route(id)),
            Click::Execute(message, tool) => self.open_execute(&message, &tool),
            Click::RevertClear => {
                let c = self.client.clone();
                self.call(async move { c.revert_clear(&sid).await }, |_, _| {});
            }
            Click::JumpBottom => self.view_mut_of(&sid).scroll_from_bottom = 0,
            Click::QueuedDialog => {
                self.run_command("session.queued_prompts", None);
            }
            Click::ShellOutput(_) | Click::SessionLink(_) => {}
            Click::Custom(x) => {
                self.run_command(&x, None);
            }
        }
        self.dirty = true;
    }
}

fn commit_text(f: &Value, text: &str) -> Result<Value, String> {
    let v = match F::kind(f) {
        "number" | "integer" => {
            if text.trim().is_empty() {
                return F::validate(f, None).map(Err).unwrap_or(Ok(Value::Null));
            }
            match text.trim().parse::<f64>() {
                Ok(n) => json!(n),
                Err(_) => return Err("Expected a number".into()),
            }
        }
        "multiselect" => {
            return Ok(Value::String(text.to_string()));
        }
        _ => Value::String(text.to_string()),
    };
    match F::validate(f, Some(&v)) {
        Some(e) => Err(e),
        None => Ok(v),
    }
}

fn set_answer(ui: &mut FormUi, f: &Value, v: Value) {
    if v.is_null() {
        return;
    }
    let key = F::key(f);
    if F::kind(f) == "multiselect" {
        let mut cur: Vec<Value> = ui.answers.get(&key).and_then(|a| a.as_array().cloned()).unwrap_or_default();
        if v.as_str().is_some_and(|s| !s.is_empty()) && !cur.contains(&v) {
            cur.push(v);
        }
        ui.answers.insert(key, Value::Array(cur));
        return;
    }
    ui.answers.insert(key, v);
}

fn load_text(ui: &mut FormUi, f: Option<&Value>) {
    ui.text = match f {
        Some(f) if F::textual(f) => match ui.answers.get(&F::key(f)) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Number(n)) => n.to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    };
}

// ---- `/cd ` directory suggestions -------------------------------------------

/// Split a `/cd ` query at its last `/` into (parent including the slash, leaf).
fn split_dir_query(q: &str) -> (String, String) {
    match q.rfind('/') {
        Some(i) => (q[..=i].to_string(), q[i + 1..].to_string()),
        None => (String::new(), q.to_string()),
    }
}

/// A directory for comparison: its real path when it exists, the lexical resolution otherwise.
fn canon_dir(dir: &str) -> String {
    let expanded = match dir.strip_prefix('~') {
        Some(rest) => format!("{}{}", rally_util::global::os_home().to_string_lossy(), rest),
        None => dir.to_string(),
    };
    match rally_util::fs::canonicalize(&expanded) {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(_) => crate::util::paths::resolve(&expanded),
    }
}

/// Home shown as `~` for readability. Only the display is shortened: the inserted value stays the
/// absolute path, so it works whether or not `change_directory`'s `~` expansion is involved.
fn display_dir(path: &str) -> String {
    let home = rally_util::global::os_home().to_string_lossy().trim_end_matches('/').to_string();
    if path == home {
        return "~".into();
    }
    match path.strip_prefix(&home).and_then(|rest| rest.strip_prefix('/')) {
        Some(rest) => format!("~/{rest}"),
        None => path.to_string(),
    }
}

/// The recent-directory rows of the `/cd ` popup, in MRU order: filtered by `query` (case-insensitive,
/// against both the shown `~` form and the raw path) and never the current directory.
fn recent_directory_items(recents: &[String], query: &str, current: &str) -> Vec<AcItem> {
    let q = query.trim().to_lowercase();
    let current = canon_dir(current);
    recents
        .iter()
        .map(|r| r.trim_end_matches('/'))
        .filter(|r| !r.is_empty() && canon_dir(r) != current)
        .filter(|r| q.is_empty() || display_dir(r).to_lowercase().contains(&q) || r.to_lowercase().contains(&q))
        .map(|r| AcItem {
            display: format!("{}/", display_dir(r)),
            value: format!("{r}/"),
            kind: "directory".into(),
            directory: true,
            ..Default::default()
        })
        .collect()
}

/// The absolute form of a filesystem-listing entry, for comparing it with the recents.
fn listed_dir_path(dir: &str, parent: &str, name: &str) -> String {
    let joined = match parent.strip_prefix('~') {
        Some(rest) => format!("{}{rest}{name}", rally_util::global::os_home().to_string_lossy()),
        None if parent.starts_with('/') => format!("{parent}{name}"),
        None => format!("{}/{parent}{name}", dir.trim_end_matches('/')),
    };
    canon_dir(&joined)
}

/// The `/cd ` rows: matching recent directories first (MRU order), then the filesystem listing of
/// the query's parent. `current` is the location directory, never suggested; a directory already
/// shown as a recent is not repeated from the listing.
fn directory_rows(recents: &[String], query: &str, current: &str, dir: &str, entries: &[String]) -> Vec<AcItem> {
    let (parent, leaf) = split_dir_query(query);
    let mut items = recent_directory_items(recents, query, current);
    let shown: Vec<String> = items.iter().map(|i| canon_dir(i.value.trim_end_matches('/'))).collect();
    for e in entries {
        let name = e.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if name.is_empty() || (name.starts_with('.') && leaf.is_empty()) {
            continue;
        }
        if !name.to_lowercase().starts_with(&leaf.to_lowercase()) {
            continue;
        }
        if shown.contains(&listed_dir_path(dir, &parent, name)) {
            continue;
        }
        items.push(AcItem { display: format!("{parent}{name}/"), value: format!("{parent}{name}/"), kind: "directory".into(), directory: true, ..Default::default() });
    }
    items
}

/// Wheel state of the transcript: OpenTUI's `MacOSScrollAccel` (`lib/scroll-acceleration.ts`) and
/// the scroll box's fractional remainder.
#[derive(Debug, Default)]
pub struct Wheel {
    last_tick: i64,
    intervals: Vec<f64>,
    pub remainder: f64,
}

impl Wheel {
    /// Lines for a wheel tick at `now` (ms): 1 for a tick that starts a streak, more the tighter
    /// the last three intervals, at most 6. Ticks under 6 ms apart (terminals that send several
    /// per notch) count as part of the previous one.
    pub fn tick(&mut self, now: i64) -> f64 {
        const A: f64 = 0.8;
        const TAU: f64 = 3.0;
        const MAX: f64 = 6.0;
        let dt = if self.last_tick != 0 { Some((now - self.last_tick) as f64) } else { None };
        let Some(dt) = dt.filter(|dt| *dt <= 150.0) else {
            self.last_tick = now;
            self.intervals.clear();
            return 1.0;
        };
        if dt < 6.0 {
            return 1.0;
        }
        self.last_tick = now;
        self.intervals.push(dt);
        if self.intervals.len() > 3 {
            self.intervals.remove(0);
        }
        let avg = self.intervals.iter().sum::<f64>() / self.intervals.len() as f64;
        let velocity = 100.0 / avg;
        (1.0 + A * ((velocity / TAU).exp() - 1.0)).min(MAX)
    }
}

#[cfg(test)]
mod tests {
    use crate::keymap::Stroke;

    /// The palette lists one row per command (its canonical slash name); aliases are not rows.
    #[test]
    fn slash_palette_lists_one_row_per_command() {
        let a = super::super::tests::app();
        let items = a.slash_items("");
        let displays: Vec<&str> = items.iter().map(|i| i.display.trim()).collect();
        assert_eq!(displays.iter().filter(|d| **d == "/open").count(), 1, "{displays:?}");
        assert_eq!(displays.iter().filter(|d| **d == "/sessions").count(), 1, "{displays:?}");
        // No alias gets a row of its own.
        for alias in ["/project", "/projects", "/resume", "/continue", "/thinking", "/effort", "/web", "/quit", "/q"] {
            assert!(!displays.contains(&alias), "{alias} should not be listed: {displays:?}");
        }
    }

    /// Typing an alias still surfaces the command's single canonical row.
    #[test]
    fn slash_palette_finds_a_command_by_alias() {
        let a = super::super::tests::app();
        for query in ["project", "projects", "proj"] {
            let items = a.slash_items(query);
            let first = items.first().unwrap_or_else(|| panic!("no match for {query}"));
            assert_eq!(first.value, "open.menu", "{query}: {:?}", items.iter().map(|i| (&i.display, &i.value)).collect::<Vec<_>>());
            assert_eq!(first.display.trim(), "/open", "{query}");
        }
    }

    /// Typing an alias and pressing enter runs the command it belongs to.
    #[test]
    fn slash_alias_executes_its_command() {
        let mut a = super::super::tests::app();
        for c in "/project".chars() {
            a.on_key(Stroke::key(&c.to_string()));
        }
        let ac = a.autocomplete.clone().expect("autocomplete open");
        assert_eq!(ac.items[0].display.trim(), "/open");
        a.on_key(Stroke::key("return"));
        assert_eq!(a.dialogs.last().map(|d| d.purpose.as_str()), Some("open"));
    }

    fn dirs(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    /// `/cd ` offers re-used directories before the filesystem listing, in MRU order, and never
    /// the directory the user is already in.
    #[test]
    fn cd_autocomplete_lists_recent_directories_first() {
        let recents = dirs(&["/work/proj/beta", "/work/alpha", "/work/proj"]);
        let entries = dirs(&["beta", "gamma"]);
        let items = super::directory_rows(&recents, "", "/work/proj", "/work/proj", &entries);
        let values: Vec<&str> = items.iter().map(|i| i.value.as_str()).collect();
        // beta and alpha are recents, the listing's beta is not repeated, gamma follows.
        assert_eq!(values, vec!["/work/proj/beta/", "/work/alpha/", "gamma/"]);
        assert!(items.iter().all(|i| i.kind == "directory" && i.directory));
        // The current directory is not suggested, even if it is the only match.
        let values: Vec<String> = super::directory_rows(&dirs(&["/work/proj"]), "proj", "/work/proj", "/work/proj", &[]).into_iter().map(|i| i.value).collect();
        assert!(values.is_empty(), "{values:?}");
    }

    #[test]
    fn cd_autocomplete_filters_recents_by_query() {
        let recents = dirs(&["/work/beta", "/work/alpha"]);
        let values = |q: &str| -> Vec<String> {
            super::directory_rows(&recents, q, "/elsewhere", "/elsewhere", &[]).into_iter().map(|i| i.value).collect()
        };
        assert_eq!(values(""), vec!["/work/beta/", "/work/alpha/"]);
        assert_eq!(values("alp"), vec!["/work/alpha/"]);
        // Case-insensitive, and a partial path prefix works too.
        assert_eq!(values("WORK/B"), vec!["/work/beta/"]);
        assert_eq!(values("/work/al"), vec!["/work/alpha/"]);
        assert!(values("nope").is_empty());
    }

    /// A recent entry that the listing would also return appears once, as the recent one.
    #[test]
    fn cd_autocomplete_does_not_repeat_a_recent_in_the_listing() {
        let recents = dirs(&["/work/proj/foo", "/work/proj/bar"]);
        let entries = dirs(&["foo", "baz", ".hidden"]);
        let items = super::directory_rows(&recents, "/work/proj/", "/elsewhere", "/work/proj", &entries);
        let values: Vec<&str> = items.iter().map(|i| i.value.as_str()).collect();
        assert_eq!(values, vec!["/work/proj/foo/", "/work/proj/bar/", "/work/proj/baz/"]);
        // The listing still hides dot directories until the leaf starts with a dot.
        let items = super::directory_rows(&[], "", "/elsewhere", "/work/proj", &entries);
        assert!(!items.iter().any(|i| i.value.contains(".hidden")));
        let items = super::directory_rows(&[], ".h", "/elsewhere", "/work/proj", &entries);
        assert!(items.iter().any(|i| i.value.contains(".hidden")));
    }

    /// Home is shown as `~`, but selecting the row inserts the absolute path, which
    /// `change_directory` resolves end-to-end.
    #[test]
    fn cd_autocomplete_shows_home_as_tilde_but_inserts_an_absolute_path() {
        let home = rally_util::global::os_home().to_string_lossy().trim_end_matches('/').to_string();
        let recents = vec![format!("{home}/notes")];
        let items = super::directory_rows(&recents, "~/no", "/elsewhere", "/elsewhere", &[]);
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].display, "~/notes/");
        assert_eq!(items[0].value, format!("{home}/notes/"));
        // The absolute form finds it too.
        let items = super::directory_rows(&recents, &format!("{home}/no"), "/elsewhere", "/elsewhere", &[]);
        assert_eq!(items.len(), 1);
    }
}

// ---- A remote session's model choice never leaves this PC (Phase C) -----------------------------
//
// `switch_model` persists `ModelSelected` on the server's session row, so a chat's model used to
// follow the last PC that touched it. Everything below runs through `submit`, which is where the
// only send-site this task owns lives (`input.rs`, before the prompt).
#[cfg(test)]
mod remote_model_tests {
    use crate::api::types::{ModelInfo, ModelRef};
    use crate::app::App;
    use crate::app::AppMsg;
    use crate::app::catchup225_tests::{Handler, Log, flow};
    use crate::app::tests::session;
    use serde_json::json;
    use std::sync::Arc;

    /// Every request answers 200; `/prompt` answers with a well-formed inbox item so the call itself
    /// succeeds. Nothing here mutates server state — the log is the evidence.
    fn routes() -> Handler {
        Arc::new(|method: &str, path: &str| match (method, path) {
            ("POST", p) if p.ends_with("/prompt") => (200, json!({ "data": { "id": "msg_1", "sessionID": "ses_test", "type": "user", "payload": {}, "delivery": "steer" } })),
            _ => (200, json!({ "data": null })),
        })
    }

    /// A session pinned to `anthropic/claude-sonnet` on the server, a PC that picks `openai/gpt-5`
    /// locally — so the two differ and the guard is the only thing that can stop the POST.
    ///
    /// `local_server` is the launch flag (`--standalone`/managed service); `fleet.env` is set by a
    /// rail switch. `on_this_machine` needs both halves.
    async fn prepared(local_server: bool) -> (App, tokio::sync::mpsc::UnboundedReceiver<AppMsg>, Log, String) {
        let (mut a, rx, log) = pc(local_server).await;
        let sid = session(&mut a);
        pick(&mut a);
        (a, rx, log, sid)
    }

    /// The same PC, but on Home: no session selected, so `submit` takes the `created` path and the
    /// model would be pinned by the **create** body rather than by a switch.
    async fn prepared_home(local_server: bool) -> (App, tokio::sync::mpsc::UnboundedReceiver<AppMsg>, Log) {
        let (mut a, rx, log) = pc(local_server).await;
        assert!(a.session_id().is_none(), "Home is the create path");
        pick(&mut a);
        (a, rx, log)
    }

    /// The PC and its catalog, with a prompt typed — no model picked yet, because
    /// `model_selection` is keyed by the session (`{session}:{agent}`) and the key does not exist
    /// until the route does.
    async fn pc(local_server: bool) -> (App, tokio::sync::mpsc::UnboundedReceiver<AppMsg>, Log) {
        let (mut a, rx, log) = flow(routes()).await;
        a.opts.local_server = local_server;
        a.fleet.env = None;
        let loc = a.store.location_mut("/work/proj");
        for id in ["gpt-5", "o3"] {
            loc.models.get_or_insert_with(Vec::new).push(ModelInfo { id: id.into(), provider_id: "openai".into(), name: id.into(), status: "active".into(), enabled: true, ..Default::default() });
        }
        a.editor.insert("hello");
        (a, rx, log)
    }

    /// This PC's pick, recorded the way the picker records it.
    fn pick(a: &mut App) {
        a.set_model(ModelRef { provider_id: "openai".into(), id: "gpt-5".into(), variant: None }, false);
    }

    /// Drain queued results until `call` shows up in the request log. The switch (when there is one)
    /// is sent before the prompt, so once the prompt lands the absence of a switch is conclusive.
    async fn wait_for(a: &mut App, rx: &mut tokio::sync::mpsc::UnboundedReceiver<AppMsg>, log: &Log, call: &str) {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(3000);
        while !log.calls().iter().any(|c| c == call) {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(AppMsg::Apply(f))) => f(a),
                Ok(Some(_)) => {}
                _ => break,
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_remote_session_keeps_its_model_choice_local() {
        let (mut a, mut rx, log, sid) = prepared(false).await;
        assert!(!a.on_this_machine(), "`--server` is another machine");
        a.submit("steer");
        wait_for(&mut a, &mut rx, &log, &format!("POST /api/session/{sid}/prompt")).await;
        assert!(log.calls().iter().any(|c| c == &format!("POST /api/session/{sid}/prompt")), "the prompt was sent: {:?}", log.calls());
        assert!(
            !log.calls().iter().any(|c| c == &format!("POST /api/session/{sid}/model")),
            "no model POST for a remote session: {:?}",
            log.calls()
        );
        // The choice still drives the turn: `current_model` reads `model_selection` first.
        assert_eq!(a.current_model(), Some(ModelRef { provider_id: "openai".into(), id: "gpt-5".into(), variant: None }));
        // And that is the whole conversation with the server: the prompt, and nothing about a model.
        assert_eq!(log.calls(), vec![format!("POST /api/session/{sid}/prompt")]);
    }

    /// The remote rule must not leak into the local case: a session on this machine persists its
    /// switch exactly as it did before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_local_session_still_persists_its_model_switch() {
        let (mut a, mut rx, log, sid) = prepared(true).await;
        assert!(a.on_this_machine());
        a.submit("steer");
        wait_for(&mut a, &mut rx, &log, &format!("POST /api/session/{sid}/prompt")).await;
        assert_eq!(log.bodies(&format!("POST /api/session/{sid}/model")), vec![json!({ "model": { "providerID": "openai", "id": "gpt-5" } })], "{:?}", log.calls());
    }

    /// A rail switch keeps `local_server` true, so the launch flag alone would call a peer local.
    /// The second half of the predicate is what saves it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_switched_environment_is_remote_even_though_local_server_stayed_true() {
        let (mut a, mut rx, log, sid) = prepared(true).await;
        a.fleet.env = Some("buildbox".into());
        assert!(!a.on_this_machine(), "a switch leaves the launch flag stale");
        a.submit("steer");
        wait_for(&mut a, &mut rx, &log, &format!("POST /api/session/{sid}/prompt")).await;
        assert!(log.calls().iter().any(|c| c == &format!("POST /api/session/{sid}/prompt")), "the prompt was sent: {:?}", log.calls());
        assert!(!log.calls().iter().any(|c| c == &format!("POST /api/session/{sid}/model")), "{:?}", log.calls());
    }

    /// Two PCs, one remote chat: each keeps its own pick and neither writes to the server, so work
    /// and home no longer inherit each other's model.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_pcs_choosing_different_models_leave_the_server_untouched() {
        let (mut work, mut wrx, wlog, sid) = prepared(false).await;
        let (mut home, mut hrx, hlog, sid2) = prepared(false).await;
        assert_eq!(sid, sid2, "the same remote chat");
        home.set_model(ModelRef { provider_id: "openai".into(), id: "o3".into(), variant: None }, false);
        assert_ne!(work.current_model(), home.current_model());

        work.submit("steer");
        home.submit("steer");
        for (a, rx, log) in [(&mut work, &mut wrx, &wlog), (&mut home, &mut hrx, &hlog)] {
            wait_for(a, rx, log, &format!("POST /api/session/{sid}/prompt")).await;
        }
        for log in [&wlog, &hlog] {
            assert!(log.calls().iter().any(|c| c == &format!("POST /api/session/{sid}/prompt")), "{:?}", log.calls());
            assert!(!log.calls().iter().any(|c| c == &format!("POST /api/session/{sid}/model")), "{:?}", log.calls());
        }
        // The picks stayed apart and stayed here.
        assert_eq!(work.current_model().map(|m| m.id), Some("gpt-5".to_string()));
        assert_eq!(home.current_model().map(|m| m.id), Some("o3".to_string()));
    }

    /// The switch path was only half of it: a prompt typed on Home *creates* the session, and the
    /// create body pinned the model too. `created` is `true` exactly when no session is selected.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_remote_session_does_not_pin_its_model_either() {
        let (mut a, mut rx, log) = prepared_home(false).await;
        assert!(a.session_id().is_none(), "Home: the submit creates the session");
        assert!(!a.on_this_machine());
        a.submit("steer");
        wait_for(&mut a, &mut rx, &log, "POST /api/session").await;
        let creates = log.bodies("POST /api/session");
        assert_eq!(creates.len(), 1, "one create: {:?}", log.calls());
        assert!(creates[0].get("model").is_none(), "no model on a new remote session: {:?}", creates[0]);
        // The rest of the create body is untouched, so this cannot pass by sending nothing.
        assert_eq!(creates[0]["agent"], json!("build"));
        assert_eq!(creates[0]["location"]["directory"], json!("/work/proj"));
        // The pick stays local, and no follow-up switch is sent for the brand-new session either.
        assert_eq!(a.current_model().map(|m| m.id), Some("gpt-5".to_string()));
        assert!(!log.calls().iter().any(|c| c.contains("/model")), "{:?}", log.calls());
    }

    /// The same create on this machine still carries the model, exactly as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_local_session_still_pins_its_model() {
        let (mut a, mut rx, log) = prepared_home(true).await;
        assert!(a.session_id().is_none());
        assert!(a.on_this_machine());
        a.submit("steer");
        wait_for(&mut a, &mut rx, &log, "POST /api/session").await;
        let creates = log.bodies("POST /api/session");
        assert_eq!(creates.len(), 1, "one create: {:?}", log.calls());
        assert_eq!(creates[0]["model"], json!({ "providerID": "openai", "id": "gpt-5" }), "{:?}", creates[0]);
    }
}
