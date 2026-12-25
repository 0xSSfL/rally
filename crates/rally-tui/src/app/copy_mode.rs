//! Keyboard copy mode (`copy.mode`): vim-style motions over the last rendered frame with a visible
//! cursor, a visual selection, a `/` search and `y` to copy. The keyboard-only counterpart of the
//! mouse selection in `selection.rs`.
//!
//! Two coordinate spaces, on purpose:
//!
//! - The **prompt/Home** path selects screen cells and reuses `selection.rs`'s `Selection` for the
//!   highlight and the copy path. Its rect never scrolls, so a cell is a stable address.
//! - The **transcript** path selects transcript *lines*, not screen cells: a position is
//!   `(line, column)` where `line` indexes the rendered transcript rows. Scrolling changes which
//!   line a screen row shows but not the line itself, so a selection keeps growing across the whole
//!   chat instead of dying at the edge of the screen it started on (phase 96). The screen cursor is
//!   *derived* from the line-space focus through [`App::transcript_window`], the same mapping
//!   `draw_transcript` lays the window out with, so the two cannot drift.

use super::App;
use super::selection::Selection;
use crate::keymap::Stroke;
use crate::util::locale;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyMode {
    /// Absolute screen cell of the cursor. Authoritative for the prompt path; for the transcript
    /// path it is derived from [`CopyMode::t_focus`] (see [`App::copy_derive_cursor`]).
    pub cursor: (u16, u16),
    /// The region the cursor is clamped to.
    pub area: Rect,
    /// The visual selection's fixed end (set when `v`/`V` turns visual on). Prompt path only.
    pub anchor: (u16, u16),
    /// Pending vim count prefix.
    pub count: Option<usize>,
    /// false = navigating, true = selecting.
    pub visual: bool,
    /// The query being typed after `/` (Some while typing).
    pub search: Option<String>,
    /// The last query run, for `n`/`N`.
    pub query: Option<String>,
    /// A `g` waits for a second `g`.
    pub pending_g: bool,
    /// The copy mode is over the transcript and vertical motions may scroll it. Prompt/Home copy
    /// mode stays inside its fixed rect.
    pub transcript: bool,
    /// Transcript path: the selection's fixed end in line space `(line index, column)`. A line
    /// index is not affected by scrolling, which is exactly why the selection survives it.
    pub t_anchor: Option<(usize, usize)>,
    /// Transcript path: the moving end in line space; the screen cursor is derived from it.
    pub t_focus: Option<(usize, usize)>,
    /// Transcript path: `V` (line-wise) rather than `v` (char-wise). A line-wise selection covers
    /// whole rows, so the columns are a paint detail and never a boundary.
    pub t_linewise: bool,
}

impl App {
    /// `<leader>/`: start copy mode over the transcript, the prompt on the Home route, or the whole
    /// frame when neither has been drawn yet.
    pub fn enter_copy_mode(&mut self) {
        self.selection = None;
        let frame = self.last_frame.as_ref().map(|b| b.area).unwrap_or(Rect::new(0, 0, self.size.0.max(1), self.size.1.max(1)));
        // Focus decides the copy source: a focused terminal copies from the
        // FOCUSED PANE only (never a neighbouring split); otherwise the chat
        // first. On the Home route there is no transcript and the prompt is
        // the only content, so falling back to the whole frame would put the
        // logo, the footer and any dialog under the selection as well.
        let pane_rect = self.focused_pane_rect().map(super::terminal::pane_content_rect).unwrap_or(self.terminal_rect);
        let terminal = self.right_focus && self.terminal_dock_visible() && !pane_rect.is_empty();
        let transcript = !terminal && !self.transcript_rect.is_empty();
        let pick = if terminal {
            pane_rect
        } else if transcript {
            self.transcript_rect
        } else if !self.prompt_rect.is_empty() {
            self.prompt_rect
        } else {
            frame
        };
        // A route change can leave the previous screen's rect behind, so never trust it past the
        // frame that was actually drawn.
        let area = pick.intersection(frame);
        if area.is_empty() {
            self.info("Nothing to copy");
            return;
        }
        let cursor = (area.x, area.bottom() - 1);
        // `transcript` gates scrolling: prompt/Home copy mode moves inside its fixed rect, never
        // through chat scrollback.
        self.copy_mode = Some(CopyMode { cursor, area, anchor: cursor, transcript, ..Default::default() });
        // Line space is seeded lazily by `copy_ensure_line_space`, on the first motion or yank —
        // never here. Seeding it needs a complete transcript, and rendering every row of a huge chat
        // on `leader /` would make entering copy mode stall. Until then the cursor already sits at
        // the bottom-left of the pane, which is exactly the line `copy_seed_line_space` picks.
        self.info("Copy mode: v select · y copy · esc quit");
        self.dirty = true;
    }

    /// The visible transcript window: `(offset, total, area)` where `offset` is the index of the
    /// line drawn on the area's top row and `total` is the transcript's line count. Mirrors the
    /// arithmetic in `draw_transcript` (`max = total - h`, `offset = max - from_bottom`), which is
    /// what makes a line index here mean the same row there. Kept in one place so motion, painting
    /// and text extraction cannot drift from the draw path.
    ///
    /// `None` before the transcript has been laid out or before its cache is complete (then a line
    /// index would not be stable). `transcript_lines` is `tcache.len() + nav_slack`, set by the draw.
    pub fn transcript_window(&self) -> Option<(usize, usize, Rect)> {
        let cm = self.copy_mode.as_ref()?;
        if !cm.transcript || !self.tcache.is_complete() {
            return None;
        }
        let sid = self.session_id()?;
        let area = cm.area;
        if area.is_empty() {
            return None;
        }
        let h = area.height as usize;
        let total = self.transcript_lines.max(self.tcache.len());
        let max = total.saturating_sub(h);
        let from_bottom = self.view_of(sid).map(|v| v.scroll_from_bottom).unwrap_or(0).min(max);
        Some((max - from_bottom, total, area))
    }

    /// Put the transcript copy cursor in line space at the bottom-left cell it starts on.
    fn copy_seed_line_space(&mut self) {
        let Some((offset, total, area)) = self.transcript_window() else { return };
        let line = (offset + area.height as usize).saturating_sub(1).min(total.saturating_sub(1));
        if let Some(cm) = self.copy_mode.as_mut() {
            cm.t_focus = Some((line, 0));
            cm.t_anchor = Some((line, 0));
        }
    }

    /// Make line space available for a transcript copy: finish rendering the transcript if it is
    /// still partial (a line index above the rendered rows would not mean anything), then seed the
    /// focus from the screen if it has none yet. Called lazily by the first motion or yank rather
    /// than on entry, so entering copy mode on a huge chat stays instant.
    fn copy_ensure_line_space(&mut self) {
        if self.copy_mode.as_ref().is_none_or(|c| !c.transcript) {
            return;
        }
        if !self.tcache.is_complete() {
            self.transcript_complete();
        }
        if self.copy_mode.as_ref().is_some_and(|c| c.t_focus.is_none()) {
            self.copy_seed_line_space();
        }
    }

    /// The text of transcript line `line`, without trailing blanks: the rendered row the transcript
    /// cache holds (the same `SLine`s `draw_transcript` draws, so its columns are the screen's
    /// columns). `None` past the end of the transcript.
    fn copy_line_text(&self, line: usize) -> Option<String> {
        self.tcache.iter_from(line).next().map(|l| l.text().trim_end().to_string())
    }

    /// The last non-blank display column of transcript line `line` (what `$` lands on).
    fn copy_line_end(&self, line: usize) -> usize {
        self.copy_line_text(line).map(|t| locale::width(&t)).unwrap_or(0).saturating_sub(1)
    }

    /// The widest column the cursor may take on any line: the copy pane's last cell. `l` in vim
    /// stops at the end of a line, but copy mode covers the blank area past it too — the row is a
    /// screen row, and stopping at the text made `l` feel stuck on short lines.
    fn copy_max_col(&self) -> usize {
        self.copy_mode.as_ref().map(|c| c.area.width as usize).unwrap_or(1).saturating_sub(1)
    }

    pub fn exit_copy_mode(&mut self) {
        if self.copy_mode.take().is_some() {
            // Nothing of the mode survives it (a pending visual selection included).
            self.selection = None;
            self.dirty = true;
        }
    }

    /// Handle a key while copy mode is active. Returns false only when copy mode is off: while it
    /// is on the mode is modal and every key is consumed.
    pub fn copy_mode_key(&mut self, s: &Stroke) -> bool {
        if self.copy_mode.is_none() {
            return false;
        }
        // The `/` prompt is its own little text field.
        if self.copy_mode.as_ref().is_some_and(|c| c.search.is_some()) {
            self.copy_search_typing(s);
            return true;
        }
        // A transcript copy needs line space for a vertical motion or a yank; seed it on first use.
        self.copy_ensure_line_space();
        // Copy mode captures its rect on entry; a resize or dock change can stale it. Re-read the
        // live transcript rect before handling the key so motions and selection bounds stay on screen.
        if let Some(cm) = self.copy_mode.as_mut()
            && cm.transcript
            && !self.transcript_rect.is_empty()
        {
            let frame = self.last_frame.as_ref().map(|b| b.area).unwrap_or(Rect::new(0, 0, self.size.0.max(1), self.size.1.max(1)));
            let new_area = self.transcript_rect.intersection(frame);
            if !new_area.is_empty() && new_area != cm.area {
                let clamp = |p: (u16, u16), a: Rect| -> (u16, u16) {
                    let x = p.0.saturating_sub(a.x).min(a.width.saturating_sub(1));
                    let y = p.1.saturating_sub(a.y).min(a.height.saturating_sub(1));
                    (a.x + x, a.y + y)
                };
                cm.cursor = clamp(cm.cursor, new_area);
                cm.anchor = clamp(cm.anchor, new_area);
                cm.area = new_area;
                self.copy_sync_visual();
            }
        }
        // Digits build a count prefix; any other key takes (and clears) it.
        if let Some(c) = s.is_char()
            && c.is_ascii_digit()
            && c != '0'
            && !s.ctrl
            && !s.meta
        {
            if let Some(cm) = self.copy_mode.as_mut() {
                let d = c.to_digit(10).unwrap_or(1) as usize;
                cm.count = Some(cm.count.unwrap_or(0).saturating_mul(10).saturating_add(d));
                cm.pending_g = false;
            }
            return true;
        }
        let n = self.copy_take_count();
        if s.ctrl {
            // Neovim's ctrl motions, which used to be swallowed here and did nothing. `ctrl+d`/`ctrl+u`
            // move half a screen and `ctrl+f`/`ctrl+b` a whole one, cursor and view together, so they
            // read the same as the scroll keys the app already has.
            let half = self.copy_mode.as_ref().map(|c| (c.area.height as usize / 2).max(1)).unwrap_or(1);
            match s.name.as_str() {
                "c" => self.exit_copy_mode(),
                "d" => self.copy_scroll_by(half.saturating_mul(n), false),
                "u" => self.copy_scroll_by(half.saturating_mul(n), true),
                "f" => {
                    let page = self.copy_mode.as_ref().map(|c| c.area.height as usize).unwrap_or(1);
                    self.copy_scroll_by(page.saturating_mul(n), false);
                }
                "b" => {
                    let page = self.copy_mode.as_ref().map(|c| c.area.height as usize).unwrap_or(1);
                    self.copy_scroll_by(page.saturating_mul(n), true);
                }
                _ => {}
            }
            return true;
        }
        if s.meta || s.super_ || s.hyper {
            return true;
        }
        let key = s.name.as_str();
        let was_g = self.copy_mode.as_ref().is_some_and(|c| c.pending_g);
        if was_g && !(key == "g" && !s.shift) {
            if let Some(cm) = self.copy_mode.as_mut() {
                cm.pending_g = false;
            }
        }
        let (a, is_transcript) = match self.copy_mode.as_ref() {
            Some(cm) => (cm.area, cm.transcript),
            None => return true,
        };
        // Line space only exists once the transcript cache is complete; before that copy mode keeps
        // the screen-cell behaviour it had, which is no worse than before.
        let line_mode = is_transcript && self.copy_mode.as_ref().is_some_and(|c| c.t_focus.is_some());
        let (cx, cy) = {
            let cm = self.copy_mode.as_ref().unwrap();
            ((cm.cursor.0 - a.x) as usize, (cm.cursor.1 - a.y) as usize)
        };
        let h = a.height as usize;
        // Transcript motions are in line space; the screen cell is derived. The column is shared
        // with the prompt path's visual column so both feel the same.
        let t_col = self.copy_mode.as_ref().and_then(|c| c.t_focus).map(|f| f.1).unwrap_or(cx);
        let t_line = self.copy_mode.as_ref().and_then(|c| c.t_focus).map(|f| f.0).unwrap_or(0);
        match key {
            "h" | "left" => {
                if line_mode {
                    self.copy_set_focus_col(t_col.saturating_sub(n));
                } else {
                    self.copy_move_to(cx.saturating_sub(n), cy);
                }
            }
            "l" | "right" => {
                if line_mode {
                    self.copy_set_focus_col(t_col.saturating_add(n));
                } else {
                    self.copy_move_to(cx.saturating_add(n), cy);
                }
            }
            "j" | "down" => {
                if line_mode {
                    self.copy_move_vertical(n, false);
                } else {
                    self.copy_move_to(cx, cy.saturating_add(n));
                }
            }
            "k" | "up" => {
                if line_mode {
                    self.copy_move_vertical(n, true);
                } else {
                    self.copy_move_to(cx, cy.saturating_sub(n));
                }
            }
            "0" | "home" => {
                if line_mode {
                    self.copy_set_focus_col(0);
                } else {
                    self.copy_move_to(0, cy);
                }
            }
            "$" | "end" => {
                if line_mode {
                    let end = self.copy_line_end(t_line);
                    self.copy_set_focus_col(end);
                } else {
                    let end = self.copy_grid().map(|g| Self::copy_row_end(&g, cy)).unwrap_or(0);
                    self.copy_move_to(end, cy);
                }
            }
            "w" => {
                if line_mode {
                    self.copy_word_line(true, n);
                } else {
                    self.copy_word(true);
                }
            }
            "b" => {
                if line_mode {
                    self.copy_word_line(false, n);
                } else {
                    self.copy_word(false);
                }
            }
            "pageup" => {
                let delta = h.saturating_mul(n).max(1);
                if line_mode {
                    self.copy_move_vertical(delta, true);
                } else {
                    self.copy_move_to(cx, cy.saturating_sub(delta));
                }
            }
            "pagedown" => {
                let delta = h.saturating_mul(n).max(1);
                if line_mode {
                    self.copy_move_vertical(delta, false);
                } else {
                    self.copy_move_to(cx, cy.saturating_add(delta));
                }
            }
            "g" if s.shift => {
                if line_mode {
                    self.copy_g_bottom();
                } else {
                    self.copy_move_to(cx, h.saturating_sub(1));
                }
            }
            "g" => {
                if was_g {
                    if line_mode {
                        self.copy_g_top();
                    } else {
                        self.copy_move_to(0, 0);
                    }
                } else if let Some(cm) = self.copy_mode.as_mut() {
                    cm.pending_g = true;
                }
            }
            "v" if s.shift => {
                if line_mode {
                    // Line-wise visual (`V`): the whole focus line, anchor at its first column. The
                    // columns only place the cursor; `t_linewise` is what makes the selection cover
                    // whole rows however far the focus walks. As in vim, `V` while already selecting
                    // line-wise leaves visual mode, and `V` after `v` widens the same block to whole
                    // lines.
                    let end = self.copy_line_end(t_line);
                    let anchor_line = self.copy_mode.as_ref().and_then(|c| c.t_anchor).map(|a| a.0).unwrap_or(t_line);
                    if let Some(cm) = self.copy_mode.as_mut() {
                        if cm.visual && cm.t_linewise {
                            cm.visual = false;
                            cm.t_linewise = false;
                        } else {
                            cm.visual = true;
                            cm.t_linewise = true;
                            cm.t_anchor = Some((anchor_line, 0));
                            cm.t_focus = Some((t_line, end));
                        }
                    }
                    self.copy_derive_cursor();
                } else {
                    let end = self.copy_grid().map(|g| Self::copy_row_end(&g, cy)).unwrap_or(0);
                    if let Some(cm) = self.copy_mode.as_mut() {
                        cm.visual = true;
                        cm.anchor = (a.x, cm.cursor.1);
                        cm.cursor = (a.x + end as u16, cm.cursor.1);
                    }
                }
                self.copy_sync_visual();
                self.dirty = true;
            }
            "v" => {
                if let Some(cm) = self.copy_mode.as_mut() {
                    // Vim: `v` inside a line-wise (`V`) selection narrows it to char-wise and keeps
                    // both ends; otherwise `v` toggles visual mode and anchors on the cursor.
                    let narrow = cm.visual && cm.transcript && cm.t_linewise;
                    if narrow {
                        cm.t_linewise = false;
                    } else {
                        cm.visual = !cm.visual;
                        if cm.visual {
                            cm.anchor = cm.cursor;
                            if cm.transcript {
                                cm.t_anchor = cm.t_focus;
                                cm.t_linewise = false;
                            }
                        } else {
                            cm.t_linewise = false;
                        }
                    }
                }
                self.copy_sync_visual();
                self.dirty = true;
            }
            "y" | "return" => {
                let (visual, line_mode) = self.copy_mode.as_ref().map(|c| (c.visual, c.transcript && c.t_focus.is_some())).unwrap_or((false, false));
                if visual {
                    if line_mode {
                        self.copy_transcript_selection();
                    } else {
                        self.copy_selection();
                    }
                }
                self.exit_copy_mode();
            }
            "escape" | "q" => self.exit_copy_mode(),
            "/" => {
                if let Some(cm) = self.copy_mode.as_mut() {
                    cm.search = Some(String::new());
                }
                self.dirty = true;
            }
            "n" => {
                let q = self.copy_mode.as_ref().and_then(|c| c.query.clone());
                match q {
                    Some(q) => {
                        if !self.copy_search(&q, !s.shift) {
                            self.info("No match");
                        }
                    }
                    None => self.info("No search pattern"),
                }
            }
            _ => {}
        }
        true
    }

    fn copy_take_count(&mut self) -> usize {
        self.copy_mode.as_mut().and_then(|c| c.count.take()).unwrap_or(1).max(1)
    }

    /// Transcript path: set the focus column on the current line, clamped to the pane.
    fn copy_set_focus_col(&mut self, col: usize) {
        let Some((line, current)) = self.copy_mode.as_ref().and_then(|c| c.t_focus) else { return };
        let col = col.min(self.copy_max_col());
        if col == current {
            return;
        }
        if let Some(cm) = self.copy_mode.as_mut() {
            cm.t_focus = Some((line, col));
        }
        self.copy_after_move();
    }

    /// Transcript path: `w`/`b`, which walk word starts on the focus line. Across a line boundary the
    /// cursor steps to the neighbouring line, so the motion keeps working through a scrolled view.
    fn copy_word_line(&mut self, forward: bool, n: usize) {
        for _ in 0..n {
            let Some((line, col)) = self.copy_mode.as_ref().and_then(|c| c.t_focus) else { return };
            let Some(text) = self.copy_line_text(line) else { return };
            let chars: Vec<char> = text.chars().collect();
            let found = if forward {
                let mut prev_blank = chars.get(col).is_none_or(|c| c.is_whitespace());
                (col + 1..chars.len()).find(|&i| {
                    let blank = chars[i].is_whitespace();
                    let hit = !blank && prev_blank;
                    prev_blank = blank;
                    hit
                })
            } else {
                // Back over blanks to the end of the previous word, then to its first character.
                let mut i = col.min(chars.len().saturating_sub(1));
                if i >= chars.len() {
                    i = chars.len().saturating_sub(1);
                }
                while i > 0 && chars[i].is_whitespace() {
                    i -= 1;
                }
                while i > 0 && !chars[i - 1].is_whitespace() {
                    i -= 1;
                }
                (i < col).then_some(i)
            };
            match found {
                Some(c) => {
                    if let Some(cm) = self.copy_mode.as_mut() {
                        cm.t_focus = Some((line, c));
                    }
                    self.copy_after_move();
                }
                None => {
                    // No word left on this line: step to the neighbouring line, as vim does. Going
                    // back lands on the *start* of the previous line's last word, not on its last
                    // column, so a `b` from a line's first column lands where `b` again would.
                    let next = if forward { line + 1 } else { line.checked_sub(1).unwrap_or(usize::MAX) };
                    if next >= self.tcache.len() {
                        return;
                    }
                    let col = if forward { 0 } else { self.copy_last_word_start(next) };
                    self.copy_set_focus_line_col(next, col);
                }
            }
        }
    }

    /// Set the transcript focus to `(line, col)` and derive the cursor, scrolling if needed.
    /// The display column where the last word of transcript line `line` starts (0 for a line with
    /// no word at all). The `b` fallback: stepping back to the previous line must land on a word
    /// start, not on the line's last column.
    fn copy_last_word_start(&self, line: usize) -> usize {
        let Some(text) = self.copy_line_text(line) else { return 0 };
        let trimmed = text.trim_end();
        if trimmed.is_empty() {
            return 0;
        }
        let start = trimmed
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map(|(i, c)| i + c.len_utf8())
            .unwrap_or(0);
        locale::width(&trimmed[..start])
    }

    /// Set the transcript focus to `(line, col)` and derive the cursor, scrolling the view as far as
    /// the jump needs: a search can land many screens away, so one line of scroll is not enough.
    /// The target is put on the edge row it came from (top when it is above, bottom when below), so
    /// the match shows with its following context.
    fn copy_set_focus_line_col(&mut self, line: usize, col: usize) {
        let Some((offset, total, area)) = self.transcript_window() else { return };
        let h = area.height as usize;
        let line = line.min(total.saturating_sub(1));
        if h > 0 && (line < offset || line >= offset + h) {
            // `draw_transcript` lays the window out as `offset = max - from_bottom`, so an older
            // line means a smaller offset and a larger `scroll_from_bottom`.
            let want = if line < offset { line } else { line + 1 - h };
            if want < offset {
                self.scroll(true, offset - want);
                self.copy_pin_after_scroll(true);
            } else if want > offset {
                self.scroll(false, want - offset);
                self.copy_pin_after_scroll(false);
            }
        }
        let target = col.min(self.copy_max_col());
        if let Some(cm) = self.copy_mode.as_mut() {
            cm.t_focus = Some((line, target));
        }
        self.copy_after_move();
    }

    fn copy_move_to(&mut self, x: usize, y: usize) {
        {
            let Some(cm) = self.copy_mode.as_mut() else { return };
            let (w, h) = (cm.area.width as usize, cm.area.height as usize);
            let x = x.min(w.saturating_sub(1));
            let y = y.min(h.saturating_sub(1));
            cm.cursor = (cm.area.x + x as u16, cm.area.y + y as u16);
            cm.pending_g = false;
        }
        self.copy_sync_visual();
        self.dirty = true;
    }

    /// Neovim-like vertical motion through the transcript: move `n` lines in line space, scrolling
    /// the view by one line at a time when the cursor reaches an edge. `up` means `k`/older; `down`
    /// means `j`/newer.
    ///
    /// The cursor moves in line space, so a scroll changes which screen row it sits on but never
    /// which line it selects. Scrolling goes through `App::scroll`, so it keeps `max`/`nav_slack`
    /// clamping and the `fetch_older` trigger. When a scroll is clamped (top/bottom of history),
    /// the cursor stops at the edge.
    fn copy_move_vertical(&mut self, n: usize, up: bool) {
        let Some(cm) = self.copy_mode.as_ref() else { return };
        if !cm.transcript {
            return;
        }
        for _ in 0..n {
            let Some((offset, total, area)) = self.transcript_window() else { return };
            let h = area.height as usize;
            if h == 0 || total == 0 {
                return;
            }
            let Some((line, col)) = self.copy_mode.as_ref().and_then(|c| c.t_focus) else { return };
            let target = if up { line.checked_sub(1) } else if line + 1 < total { Some(line + 1) } else { None };
            let Some(target) = target else { break };
            // Scroll one line when the target would leave the window. `scroll` clamps at the ends
            // of history and triggers the older-message fetch; re-read the window afterwards
            // because a fetch (or a clamp) may have moved `offset` differently.
            if target < offset {
                self.copy_scroll_one(true);
            } else if target >= offset + h {
                self.copy_scroll_one(false);
            }
            let Some((offset, _, _)) = self.transcript_window() else { return };
            // A clamped scroll (top of history) can leave the target above the visible window.
            let target = target.clamp(offset, offset + h.saturating_sub(1));
            if let Some(cm) = self.copy_mode.as_mut() {
                cm.t_focus = Some((target, col));
                cm.pending_g = false;
            }
            self.copy_after_move();
        }
    }

    /// Scroll one line through `App::scroll`, returning whether the view actually moved.
    fn copy_scroll_one(&mut self, up: bool) -> bool {
        let Some(sid) = self.session_id().map(|s| s.to_string()) else { return false };
        let before = self.view_of(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
        self.scroll(up, 1);
        let moved = self.view_of(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0) != before;
        if moved {
            self.copy_pin_after_scroll(up);
        }
        moved
    }

    /// Scroll `n` lines and move the line-space cursor with the view, the way vim's `ctrl+d`/`ctrl+u`
    /// move the cursor half a page rather than dragging it to an edge. Clamped at both ends of the
    /// history.
    fn copy_scroll_by(&mut self, n: usize, up: bool) {
        let Some(cm) = self.copy_mode.as_ref() else { return };
        if !cm.transcript {
            // Prompt/Home copy mode has no scrollback to move through; the cursor walks its rect.
            let (cx, cy) = ((cm.cursor.0 - cm.area.x) as usize, (cm.cursor.1 - cm.area.y) as usize);
            let h = cm.area.height as usize;
            if up {
                self.copy_move_to(cx, cy.saturating_sub(n));
            } else {
                self.copy_move_to(cx, cy.saturating_add(n).min(h.saturating_sub(1)));
            }
            return;
        }
        let Some((_, _, _)) = self.transcript_window() else { return };
        let Some((line, col)) = cm.t_focus else { return };
        // The view scrolls by `n`; the cursor moves the same `n` lines, so it keeps its screen row.
        let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
        let before = self.view_of(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
        self.scroll(up, n);
        let after = self.view_of(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
        let moved = after.abs_diff(before);
        let Some((offset, total, area)) = self.transcript_window() else { return };
        let h = area.height as usize;
        let target = if up { line.saturating_sub(moved) } else { (line + moved).min(total.saturating_sub(1)) };
        // A clamped scroll (top or live bottom) leaves the target outside the window; clamp it so
        // the cursor never paints outside the copy area.
        let target = target.clamp(offset, offset + h.saturating_sub(1));
        if let Some(cm) = self.copy_mode.as_mut() {
            cm.t_focus = Some((target, col));
            cm.pending_g = false;
        }
        self.copy_after_move();
    }

    /// After a transcript scroll: keep the cursor on its edge row, and — crucially — leave the
    /// line-space anchor where it is. A scroll changes which line a screen row shows, not which
    /// line the anchor addresses, so moving the anchor is exactly the bug this mode used to have:
    /// the selection was pinned to one screen and could never grow past it (phase 96).
    fn copy_pin_after_scroll(&mut self, up: bool) {
        let Some(cm) = self.copy_mode.as_mut() else { return };
        let a = cm.area;
        let x = cm.cursor.0.min(a.right().saturating_sub(1)).max(a.x);
        let y = if up { a.y } else { a.bottom().saturating_sub(1) };
        cm.cursor = (x, y);
        cm.pending_g = false;
        let transcript = cm.transcript;
        if !transcript && cm.visual {
            // Prompt path: a cell-space selection cannot survive the text under it changing, so
            // re-anchoring keeps it honest and on screen.
            cm.anchor = cm.cursor;
        }
        self.copy_sync_visual();
        self.dirty = true;
    }

    /// `gg`: the oldest loaded line. The scroll goes through the view's own clamp (`nav_slack`), so it
    /// stops at the top of what is fetched; `scroll` is what triggers the fetch for older messages.
    fn copy_g_top(&mut self) {
        if let Some(sid) = self.session_id().map(|s| s.to_string()) {
            // `transcript_complete` recomputes `transcript_lines` from the rendered cache. Keep the
            // larger total: a transcript whose rows are not all rendered yet still has real history
            // above the window, and `gg` must be allowed to reach it (`scroll` clamps at `max`).
            let known = self.transcript_lines;
            self.transcript_complete();
            self.transcript_lines = self.transcript_lines.max(known);
            let slack = self.view_of(&sid).map(|v| v.nav_slack).unwrap_or(0);
            let max = self.transcript_lines.saturating_sub(self.transcript_rect.height as usize + slack);
            let v = self.view_mut_of(&sid);
            v.scroll_from_bottom = max;
            v.nav_slack = 0;
            // The cursor goes to the oldest line in line space; the anchor stays where it was, so a
            // visual selection started at the bottom now spans the whole chat.
            let col = self.copy_mode.as_ref().and_then(|c| c.t_focus).map(|f| f.1).unwrap_or(0);
            if let Some(cm) = self.copy_mode.as_mut() {
                let x = cm.cursor.0;
                cm.cursor = (x.min(cm.area.right().saturating_sub(1)).max(cm.area.x), cm.area.y);
                cm.pending_g = false;
                if cm.transcript {
                    cm.t_focus = Some((0, col));
                }
            }
            if self.copy_mode.as_ref().is_some_and(|c| c.transcript) {
                self.copy_derive_cursor();
            }
            self.copy_sync_visual();
            self.dirty = true;
        }
    }

    fn copy_g_bottom(&mut self) {
        // G: return to live bottom (scroll_from_bottom == 0)
        if let Some(sid) = self.session_id().map(|s| s.to_string()) {
            self.view_mut_of(&sid).scroll_from_bottom = 0;
            self.view_mut_of(&sid).nav_slack = 0;
            let bottom_y = self.copy_mode.as_ref().map(|c| c.area.bottom().saturating_sub(1)).unwrap_or(0);
            let col = self.copy_mode.as_ref().and_then(|c| c.t_focus).map(|f| f.1).unwrap_or(0);
            let total = self.transcript_lines.max(self.tcache.len());
            if let Some(cm) = self.copy_mode.as_mut() {
                let x = cm.cursor.0;
                cm.cursor = (x.min(cm.area.right().saturating_sub(1)).max(cm.area.x), bottom_y);
                cm.pending_g = false;
                if cm.transcript {
                    cm.t_focus = Some((total.saturating_sub(1), col));
                }
            }
            if self.copy_mode.as_ref().is_some_and(|c| c.transcript) {
                self.copy_derive_cursor();
            }
            self.copy_sync_visual();
            self.dirty = true;
        }
    }

    /// Derive the screen cursor from the line-space focus, using the same window the draw path uses
    /// (`offset` = the line on the area's top row). A line outside the window pins the cursor to
    /// that edge row, so it can never paint outside the copy area.
    fn copy_derive_cursor(&mut self) {
        let Some((offset, _total, area)) = self.transcript_window() else { return };
        let Some((line, col)) = self.copy_mode.as_ref().and_then(|c| c.t_focus) else { return };
        let h = area.height as usize;
        if h == 0 {
            return;
        }
        let row = line.saturating_sub(offset).min(h.saturating_sub(1));
        let x = area.x.saturating_add((col as u16).min(area.width.saturating_sub(1)));
        let y = area.y.saturating_add(row as u16);
        if let Some(cm) = self.copy_mode.as_mut() {
            cm.cursor = (x, y);
        }
    }

    /// Everything a transcript motion does after moving in line space: derive the screen cursor,
    /// refresh the visual state and schedule a frame.
    fn copy_after_move(&mut self) {
        self.copy_derive_cursor();
        self.copy_sync_visual();
        self.dirty = true;
    }

    /// Visual mode keeps `App::selection` in step with the cursor, `dragged` so the highlight paints
    /// and `y` finds text (`draw_selection` and `copy_selection` both require it).
    ///
    /// The transcript path deliberately leaves `selection` alone: its anchor/focus are line indexes,
    /// not screen cells, and `Selection` is the mouse-selection type this module must not bend. Its
    /// highlight and text come from [`App::draw_copy_mode_selection`] and
    /// [`App::copy_transcript_text`] instead.
    fn copy_sync_visual(&mut self) {
        let Some(cm) = self.copy_mode.as_ref() else { return };
        if cm.transcript && cm.t_focus.is_some() {
            self.selection = None;
            return;
        }
        let (visual, anchor, cursor, area) = (cm.visual, cm.anchor, cm.cursor, cm.area);
        self.selection = if visual {
            // The highlight and the copy are both driven by `bounds`: without it the rows between
            // the ends span the whole screen and take the rail and the terminal with them. Keyboard
            // copy mode needs the same pane confinement a mouse drag got in phase 65.
            Some(Selection { anchor, focus: cursor, dragged: true, active: false, bounds: (!area.is_empty()).then_some(area) })
        } else {
            None
        };
    }

    /// Is this a transcript copy whose selection lives in line space? False before the transcript
    /// cache is complete (line indexes would not be stable yet); the mode then falls back to the
    /// screen-cell behaviour it had before, which is no worse than it was.
    fn copy_line_mode(&self) -> bool {
        self.copy_mode.as_ref().is_some_and(|c| c.transcript && c.t_focus.is_some())
    }

    /// Blankness of every cell in the area: true for spaces and empty symbols (wide-char tails).
    fn copy_grid(&self) -> Option<Vec<Vec<bool>>> {
        let buf = self.last_frame.as_ref()?;
        let a = self.copy_mode.as_ref()?.area;
        let mut grid = vec![vec![true; a.width as usize]; a.height as usize];
        for (ry, row) in grid.iter_mut().enumerate() {
            for (cx, cell) in row.iter_mut().enumerate() {
                let (x, y) = (a.x + cx as u16, a.y + ry as u16);
                if x < buf.area.left() || x >= buf.area.right() || y < buf.area.top() || y >= buf.area.bottom() {
                    continue;
                }
                *cell = buf[(x, y)].symbol().trim().is_empty();
            }
        }
        Some(grid)
    }

    /// The area's cells as lowercase chars (spaces outside the rendered frame).
    fn copy_chars(&self) -> Option<Vec<Vec<char>>> {
        let buf = self.last_frame.as_ref()?;
        let a = self.copy_mode.as_ref()?.area;
        let mut rows = Vec::with_capacity(a.height as usize);
        for y in a.top()..a.bottom() {
            let mut row = Vec::with_capacity(a.width as usize);
            for x in a.left()..a.right() {
                let ch = if x < buf.area.left() || x >= buf.area.right() || y < buf.area.top() || y >= buf.area.bottom() {
                    ' '
                } else {
                    buf[(x, y)].symbol().chars().next().unwrap_or(' ')
                };
                row.push(ch.to_ascii_lowercase());
            }
            rows.push(row);
        }
        Some(rows)
    }

    fn copy_row_end(grid: &[Vec<bool>], y: usize) -> usize {
        grid.get(y).and_then(|row| row.iter().rposition(|b| !*b)).unwrap_or(0)
    }

    /// `w`/`b`: the next / previous word start, row-major across the area, wrapping once.
    fn copy_word(&mut self, forward: bool) {
        let Some(grid) = self.copy_grid() else { return };
        let Some(cm) = self.copy_mode.as_ref() else { return };
        let a = cm.area;
        let (w, h) = (a.width as usize, a.height as usize);
        if w == 0 || h == 0 {
            return;
        }
        let cx = (cm.cursor.0 - a.x) as usize;
        let cy = (cm.cursor.1 - a.y) as usize;
        let total = w * h;
        let start = cy * w + cx;
        let blank = |i: usize| grid[i / w][i % w];
        let mut target = start;
        if forward {
            let mut prev = blank(start);
            for k in 1..=total {
                let i = (start + k) % total;
                let b = blank(i);
                if !b && prev {
                    target = i;
                    break;
                }
                prev = b;
            }
        } else {
            let mut i = start;
            let mut steps = 0;
            // Back over blanks to the end of the previous word…
            for _ in 0..total {
                i = (i + total - 1) % total;
                if !blank(i) {
                    break;
                }
            }
            // …then back to its first cell.
            while steps < total {
                let prev = (i + total - 1) % total;
                if blank(prev) {
                    break;
                }
                i = prev;
                steps += 1;
            }
            target = i;
        }
        self.copy_move_to(target % w, target / w);
    }

    /// The text-search prompt after `/`: printable keys append, backspace deletes, enter searches,
    /// escape cancels back to navigation.
    fn copy_search_typing(&mut self, s: &Stroke) {
        self.dirty = true;
        if s.name == "escape" && !s.ctrl {
            if let Some(cm) = self.copy_mode.as_mut() {
                cm.search = None;
            }
            return;
        }
        if s.name == "backspace" && !s.ctrl {
            if let Some(cm) = self.copy_mode.as_mut()
                && let Some(buf) = cm.search.as_mut()
            {
                buf.pop();
            }
            return;
        }
        if s.name == "return" || s.name == "enter" {
            let query = self.copy_mode.as_mut().and_then(|c| {
                let q = c.search.take().unwrap_or_default();
                if q.is_empty() {
                    None
                } else {
                    c.query = Some(q.clone());
                    Some(q)
                }
            });
            if let Some(q) = query
                && !self.copy_search(&q, true)
            {
                self.info("No match");
            }
            return;
        }
        if let Some(c) = s.is_char()
            && let Some(cm) = self.copy_mode.as_mut()
        {
            cm.search.get_or_insert_with(String::new).push(c);
        }
    }

    /// Move to the next (forward) or previous occurrence of `query`, from the cursor, wrapping once.
    /// Plain case-insensitive substring, no regex. On the transcript the search walks the rendered
    /// lines (so it can find text above the window); on the prompt it walks the frame's cells.
    fn copy_search(&mut self, query: &str, forward: bool) -> bool {
        if self.copy_line_mode() {
            return self.copy_search_lines(query, forward);
        }
        let Some(grid) = self.copy_chars() else { return false };
        let Some(cm) = self.copy_mode.as_ref() else { return false };
        let a = cm.area;
        let (w, h) = (a.width as usize, a.height as usize);
        if w == 0 || h == 0 {
            return false;
        }
        let q: Vec<char> = query.to_lowercase().chars().collect();
        if q.is_empty() || q.len() > w {
            return false;
        }
        let cx = (cm.cursor.0 - a.x) as usize;
        let cy = (cm.cursor.1 - a.y) as usize;
        let total = w * h;
        let start = (cy * w + cx).min(total - 1);
        let mut found = None;
        for k in 1..=total {
            let i = if forward { (start + k) % total } else { (start + total - k) % total };
            let (y, x) = (i / w, i % w);
            if x + q.len() > w {
                continue;
            }
            if grid[y][x..x + q.len()] == q[..] {
                found = Some((x, y));
                break;
            }
        }
        match found {
            Some((x, y)) => {
                self.copy_move_to(x, y);
                true
            }
            None => false,
        }
    }

    /// Transcript search: scan the rendered lines from the focus line, wrapping once, and put the
    /// cursor on the match's display column. Scrolling to it goes through `copy_set_focus_line`.
    fn copy_search_lines(&mut self, query: &str, forward: bool) -> bool {
        let needle = query.to_lowercase();
        if needle.is_empty() {
            return false;
        }
        let Some((line, _)) = self.copy_mode.as_ref().and_then(|c| c.t_focus) else { return false };
        let total = self.tcache.len();
        if total == 0 {
            return false;
        }
        for k in 1..=total {
            let l = if forward { (line + k) % total } else { (line + total - k) % total };
            let Some(text) = self.copy_line_text(l) else { continue };
            // Lowercasing can change a character's byte length (`İ` is two bytes, its lowercase
            // three), so the byte offset found in the lowercased copy is not an index into `text`.
            // Compare chars instead and measure the matched prefix in display columns.
            if let Some(col) = char_prefix_width(&text, needle.as_str()) {
                self.copy_set_focus_line_col(l, col);
                return true;
            }
        }
        false
    }

    /// The transcript visual selection in line space, ordered: `(lo_line, lo_col, hi_line, hi_col)`.
    fn copy_line_range(&self) -> Option<(usize, usize, usize, usize)> {
        let cm = self.copy_mode.as_ref().filter(|c| c.transcript)?;
        let a = cm.t_anchor?;
        let f = cm.t_focus?;
        if a.0 <= f.0 {
            Some((a.0, a.1, f.0, f.1))
        } else {
            Some((f.0, f.1, a.0, a.1))
        }
    }

    /// Paint the transcript copy-mode selection: for each visible screen row, the line it shows is
    /// `offset + row`; rows inside the line range are reversed, the first from its anchor column to
    /// the pane's right edge and the last from the pane's left edge to the focus column, the middle
    /// rows whole. Confined to the copy area intersected with the frame, so it can never reach the
    /// rail or the terminal (the phase 65/67 rule). Separate from `draw_selection`, whose cell
    /// semantics belong to the mouse.
    pub fn draw_copy_mode_selection(&self, buf: &mut Buffer) {
        if !self.copy_line_mode() {
            return;
        }
        let Some(cm) = self.copy_mode.as_ref().filter(|c| c.visual) else { return };
        let linewise = cm.t_linewise;
        let Some((lo, lo_col, hi, hi_col)) = self.copy_line_range() else { return };
        let Some((offset, _total, _)) = self.transcript_window() else { return };
        let area = cm.area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        for row in 0..area.height {
            let line = offset + row as usize;
            if line < lo || line > hi {
                continue;
            }
            // Columns are display cells within the pane; clamp so the reversal never leaves it. A
            // line-wise (`V`) selection covers whole rows, so only the row range matters there.
            let last = area.width.saturating_sub(1) as usize;
            let from = if linewise || line != lo { 0 } else { lo_col.min(last) };
            let to = if linewise || line != hi { last } else { hi_col.min(last) };
            let x0 = area.x + from as u16;
            let x1 = area.x + to.max(from) as u16;
            for x in x0..=x1 {
                if x < area.right() {
                    buf[(x, area.y + row)].modifier.insert(Modifier::REVERSED);
                }
            }
        }
    }

    /// The transcript copy-mode selection as text, built from the transcript cache rather than the
    /// frame, so it includes the pages that scrolled away. First and last lines are sliced by
    /// display column (via [`locale::width`], the renderer's own width function); middle lines are
    /// taken whole. Each row is `trim_end`ed and the rows are joined with `\n`.
    pub fn copy_transcript_text(&self) -> Option<String> {
        let (lo, lo_col, hi, hi_col) = self.copy_line_range()?;
        let linewise = self.copy_mode.as_ref().is_some_and(|c| c.t_linewise);
        let mut rows = Vec::with_capacity(hi - lo + 1);
        for line in lo..=hi {
            // A line past the rendered cache is one of the `nav_slack` blanks below the live
            // bottom: a real (empty) row, so it keeps its place in the range instead of shrinking
            // the yank by a row.
            let Some(text) = self.copy_line_text(line) else {
                rows.push(String::new());
                continue;
            };
            let slice = if linewise {
                // `V` takes whole rows: every line of the range is copied in full.
                text
            } else if lo == hi {
                slice_columns(&text, lo_col.min(hi_col), hi_col.max(lo_col), usize::MAX)
            } else if line == lo {
                slice_columns(&text, lo_col, usize::MAX, usize::MAX)
            } else if line == hi {
                slice_columns(&text, 0, hi_col, usize::MAX)
            } else {
                text
            };
            rows.push(slice.trim_end().to_string());
        }
        let out = rows.join("\n");
        if out.trim().is_empty() { None } else { Some(out) }
    }

    /// Copy the transcript selection to the clipboard (the `y` of a line-space copy).
    pub fn copy_transcript_selection(&mut self) -> bool {
        let Some(text) = self.copy_transcript_text() else { return false };
        if crate::clipboard::write(&text) {
            self.info("Copied to clipboard");
        } else {
            self.toast(super::Toast::new("error", "Failed to copy to clipboard"));
        }
        true
    }

    /// Paint the copy cursor (the selection, when visual, is painted by `draw_selection`).
    ///
    /// It is a solid block in `text.base`, the colour the chat box gives its cursor (OSC 12 in
    /// `draw`), so the two read as the same cursor. Inverting the cell instead (`REVERSED`) let the
    /// character underneath decide the colour, which is why it looked black on one row and white on
    /// the next. A `RESERVED` cell inside a visual selection would hide the block, so the cursor sets
    /// both colours explicitly and reads the same on a plain or a selected row.
    pub fn draw_copy_cursor(&self, buf: &mut Buffer) {
        let Some(cm) = self.copy_mode.as_ref() else { return };
        let (x, y) = cm.cursor;
        let a = buf.area;
        if x < a.left() || x >= a.right() || y < a.top() || y >= a.bottom() {
            return;
        }
        let t = self.theme();
        let cursor = t.text.base.tui();
        let page = t.background.base.tui();
        let cell = &mut buf[(x, y)];
        // A selection cell is `REVERSED` and an ordinary one is usually `Reset`; either way trading
        // the colours would put `Reset` on the glyph and the block would vanish. Give the glyph the
        // page colour and the block the cursor colour instead, so it reads as the cursor in both.
        cell.fg = page;
        cell.bg = cursor;
    }

    /// The footer's copy-mode line: `COPY v select y copy esc quit`, `-- VISUAL --` while selecting.
    pub fn copy_mode_hint(&self) -> Option<(String, bool)> {
        let cm = self.copy_mode.as_ref()?;
        let mut line = String::from("COPY  v select  y copy  esc quit");
        if cm.visual {
            line.push_str("  -- VISUAL --");
        }
        if let Some(q) = cm.search.as_ref().filter(|_| true) {
            line = format!("/{q}");
            if cm.visual {
                line.push_str("  -- VISUAL --");
            }
        }
        Some((line, cm.visual))
    }

    /// The number of transcript lines the current visual selection covers, for tests and the
    /// footer. `None` when nothing is selected in line space.
    pub fn copy_selected_line_count(&self) -> Option<usize> {
        let (lo, _, hi, _) = self.copy_line_range()?;
        Some(hi - lo + 1)
    }
}

/// The display column where `needle` first occurs in `text`, case-insensitively, or `None`.
///
/// Compares characters rather than lowering the whole line and searching its bytes: lowercasing
/// can change a character's byte length, so a byte offset into the lowercased copy would not index
/// the original. It also returns a *display* column, not a char index, because wide glyphs take two
/// cells and every copy-mode column is a screen cell.
fn char_prefix_width(text: &str, needle: &str) -> Option<usize> {
    let hay: Vec<char> = text.chars().flat_map(|c| c.to_lowercase()).collect();
    let pat: Vec<char> = needle.chars().flat_map(|c| c.to_lowercase()).collect();
    if pat.is_empty() || pat.len() > hay.len() {
        return None;
    }
    let (hit, _) = hay.windows(pat.len()).enumerate().find(|(_, w)| *w == pat.as_slice())?;
    // `hit` counts lowercased chars; walk the original text to the same point in display cells.
    let mut left = hit;
    let mut col = 0usize;
    for g in locale::graphemes(text) {
        let n = g.chars().flat_map(|c| c.to_lowercase()).count();
        if left < n {
            break;
        }
        left -= n;
        col += locale::width(g);
    }
    Some(col)
}

/// Byte slice of `text` between display columns `from..=to`, using the renderer's own width
/// function. A wide glyph whose cells overlap a boundary is dropped rather than split.
fn slice_columns(text: &str, from: usize, to: usize, max: usize) -> String {
    let to = to.min(max.saturating_sub(1));
    let mut out = String::new();
    let mut col = 0usize;
    for g in locale::graphemes(text) {
        let w = locale::width(g);
        if w == 0 {
            if col > from && col <= to {
                out.push_str(g);
            }
            continue;
        }
        if col >= from && col + w - 1 <= to {
            out.push_str(g);
        } else if col > to {
            break;
        }
        col += w;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app, render_buf, session};
    use super::*;
    use crate::keymap::Stroke;
    use crate::ui::text::SLine;
    /// A hand-built frame: `lines` at the top-left of a `w`-wide buffer, truncated to `w`.
    fn frame(lines: &[&str], w: u16) -> Buffer {
        let h = lines.len() as u16;
        let mut b = Buffer::empty(Rect::new(0, 0, w, h));
        for (y, line) in lines.iter().enumerate() {
            for (x, ch) in line.chars().take(w as usize).enumerate() {
                b[(x as u16, y as u16)].set_symbol(&ch.to_string());
            }
        }
        b
    }

    fn copied() -> Option<String> {
        crate::clipboard::TEST_CLIPBOARD.with(|c| c.borrow().clone())
    }

    /// An app with a session, rendered once, whose copy area and frame are the given lines.
    fn with_lines(lines: &[&str], w: u16) -> App {
        with_area(lines, w, Rect::new(0, 0, w, lines.len() as u16))
    }

    /// `with_lines` with the copy area set explicitly: a pane narrower than the frame, as when the
    /// rail or the terminal shares the screen with the chat.
    ///
    /// The transcript cache is built from the *pane slice* of each line, which is what the real
    /// cache holds: `draw_transcript` only ever renders the transcript pane, so a line in the cache
    /// starts at the pane's left column. The frame keeps the whole line so the rail is really there
    /// on screen, which is what the pane-confinement tests assert about.
    fn with_area(lines: &[&str], w: u16, area: Rect) -> App {
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 80, 24);
        a.last_frame = Some(frame(lines, w));
        a.transcript_rect = area;
        a.transcript_lines = lines.len();
        let pane: Vec<SLine> = lines
            .iter()
            .map(|l| {
                let slice: String = l.chars().skip(area.x as usize).take(area.width as usize).collect();
                SLine::new(vec![crate::ui::text::Seg::new(slice.trim_end().to_string(), Default::default())])
            })
            .collect();
        a.tcache = crate::app::tcache::TranscriptCache::from_lines(pane);
        a.enter_copy_mode();
        a
    }

    fn press(a: &mut App, keys: &[&str]) {
        for k in keys {
            a.on_key(Stroke::key(k));
        }
    }

    /// A copy-mode app over a transcript far taller than the screen, starting on the last row (the
    /// live bottom) so `k` has history above it to walk into. The transcript cache holds `total`
    /// real lines (`line 000` upward, so a yank's text can be checked), and `transcript_lines` /
    /// `transcript_rect` have to agree because `scroll` clamps against both. The frame shows the
    /// last `rows` of them.
    fn tall(total: usize, rows: u16, w: u16) -> App {
        let all: Vec<String> = (0..total).map(|i| format!("line {i:03}")).collect();
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 80, 24);
        let lines: Vec<SLine> = all.iter().map(|s| SLine::new(vec![crate::ui::text::Seg::new(s.clone(), Default::default())])).collect();
        a.tcache = crate::app::tcache::TranscriptCache::from_lines(lines);
        a.transcript_rect = Rect::new(0, 0, w, rows);
        a.transcript_lines = total;
        let sid = a.session_id().map(|s| s.to_string()).expect("session");
        a.view_mut_of(&sid).scroll_from_bottom = 0;
        // The frame shows the window the cache and scroll position lay out (the last `rows` lines).
        let offset = total.saturating_sub(rows as usize);
        let visible: Vec<String> = all[offset..].iter().map(|l| format!("{l:<width$}", width = w as usize)).collect();
        let refs: Vec<&str> = visible.iter().map(|s| s.as_str()).collect();
        a.last_frame = Some(frame(&refs, w));
        a.enter_copy_mode();
        a
    }

    /// How far the view is scrolled from the live bottom.
    fn from_bottom(a: &App) -> usize {
        let sid = a.session_id().expect("session");
        a.view_of(sid).map(|v| v.scroll_from_bottom).unwrap_or(0)
    }

    #[test]
    fn k_at_the_first_row_scrolls_the_view_up_one_line() {
        let mut a = tall(500, 20, 40);
        // The cursor starts on the last row; walk it to the top of the screen first.
        press(&mut a, &["k"]);
        let top = a.copy_mode.clone().expect("copy mode");
        for _ in 0..top.area.height {
            a.on_key(Stroke::key("k"));
        }
        let scrolled = from_bottom(&a);
        assert!(scrolled > 0, "walking k to the top edge must have scrolled the view into history");
        let cm = a.copy_mode.clone().expect("copy mode");
        assert_eq!(cm.cursor.1, cm.area.y, "the cursor stays pinned to the first row");
    }

    /// The report, as a test: `k` must walk the whole chat, not stop after one screen. The first
    /// `height - 1` presses move inside the visible area before the view starts scrolling, so the
    /// view moves by the rest — the point is that it keeps going past the first screen at all.
    #[test]
    fn a_hundred_k_walks_the_view_far_past_the_first_screen() {
        let mut a = tall(500, 20, 40);
        let rows = a.copy_mode.clone().expect("copy mode").area.height as usize;
        for _ in 0..100 {
            a.on_key(Stroke::key("k"));
        }
        assert_eq!(from_bottom(&a), 100 - (rows - 1), "100 k walks the view through history, well past one screen");
        assert!(from_bottom(&a) > rows as usize, "it got further than a single screen");
        let cm = a.copy_mode.clone().expect("copy mode");
        assert!(cm.cursor.1 < cm.area.bottom(), "the cursor never leaves the area");
        assert!(cm.cursor.1 >= cm.area.y, "the cursor never leaves the area");
    }

    /// A count has to mean lines, the way `8k` does in vim: it counts cursor steps, and the view
    /// follows once the cursor has walked to the edge.
    #[test]
    fn a_count_moves_that_many_lines() {
        let mut a = tall(500, 20, 40);
        let start_row = a.copy_mode.clone().expect("copy mode").cursor.1;
        press(&mut a, &["8", "k"]);
        let cm = a.copy_mode.clone().expect("copy mode");
        assert_eq!(cm.cursor.1, start_row - 8, "8k moves the cursor eight rows");
    }

    /// A count at the edge scrolls that many lines — and stops at the top of the history, as vim
    /// stops at the top of a file.
    #[test]
    fn a_count_at_the_edge_scrolls_that_many_lines() {
        let mut a = tall(500, 20, 40);
        // Walk the cursor to the top edge without consuming history with a count.
        let rows = a.copy_mode.clone().expect("copy mode").area.height as usize;
        for _ in 0..(rows - 1) {
            a.on_key(Stroke::key("k"));
        }
        let top = from_bottom(&a);
        assert_eq!(top, 0, "walking to the top row inside the screen has not scrolled yet");
        press(&mut a, &["8", "k"]);
        assert_eq!(from_bottom(&a), 8, "8k at the edge is eight lines of history");
    }

    #[test]
    fn ctrl_u_and_ctrl_d_move_half_a_screen() {
        let mut a = tall(500, 20, 40);
        a.on_key(Stroke { name: "u".into(), ctrl: true, ..Default::default() });
        assert_eq!(from_bottom(&a), 10, "ctrl+u is half of a 20-row area");
        a.on_key(Stroke { name: "d".into(), ctrl: true, ..Default::default() });
        assert_eq!(from_bottom(&a), 0, "ctrl+d comes back the same distance");
    }

    #[test]
    fn ctrl_b_and_ctrl_f_move_a_whole_screen() {
        let mut a = tall(500, 20, 40);
        a.on_key(Stroke { name: "b".into(), ctrl: true, ..Default::default() });
        assert_eq!(from_bottom(&a), 20, "ctrl+b is a screen back");
        a.on_key(Stroke { name: "f".into(), ctrl: true, ..Default::default() });
        assert_eq!(from_bottom(&a), 0, "ctrl+f comes back");
    }

    #[test]
    fn gg_reaches_the_oldest_loaded_line_and_g_the_live_bottom() {
        let mut a = tall(500, 20, 40);
        press(&mut a, &["g", "g"]);
        assert_eq!(from_bottom(&a), 480, "gg reaches the oldest loaded line");
        a.on_key(shift_key("g"));
        assert_eq!(from_bottom(&a), 0, "G returns to the live bottom");
    }

    #[test]
    fn scrolling_stops_at_the_live_bottom_instead_of_running_past_it() {
        let mut a = tall(500, 20, 40);
        press(&mut a, &["g", "g"]);
        assert!(from_bottom(&a) > 0, "gg moved into history");
        a.on_key(shift_key("g"));
        // Past the bottom there is nothing: `j` cannot go below the live bottom.
        for _ in 0..40 {
            a.on_key(Stroke::key("j"));
        }
        assert_eq!(from_bottom(&a), 0, "there is nothing below the live bottom");
    }

    #[test]
    fn line_wise_visual_across_a_scroll_copies_whole_lines_from_the_transcript() {
        let mut a = tall(500, 20, 40);
        // Put the cursor on the last row, start line-wise visual, then walk up into history.
        press(&mut a, &["g", "g"]);
        a.on_key(shift_key("v"));
        for _ in 0..3 {
            a.on_key(Stroke::key("k"));
        }
        assert!(a.copy_mode.as_ref().unwrap().visual, "still selecting");
        a.on_key(Stroke::key("y"));
        let text = copied().unwrap_or_default();
        assert!(!text.trim().is_empty(), "the yank copied something");
        assert!(text.contains("line "), "it copied transcript lines: {text:?}");
        assert!(a.copy_mode.is_none(), "y leaves copy mode");
    }

    #[test]
    fn the_prompt_route_never_scrolls_the_transcript() {
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 80, 24);
        a.transcript_rect = Rect::default();
        a.prompt_rect = Rect::new(0, 0, 40, 4);
        a.last_frame = Some(frame(&["a", "b", "c", "d"], 40));
        a.enter_copy_mode();
        assert!(!a.copy_mode.as_ref().unwrap().transcript, "the prompt is not the transcript");
        let before = from_bottom(&a);
        press(&mut a, &["k", "k"]);
        assert_eq!(from_bottom(&a), before, "prompt copy mode moves the cursor, never the chat");
    }

    /// A shifted key as the terminal reports it: `name` lowercased, `shift` set.
    fn shift_key(name: &str) -> Stroke {
        Stroke { name: name.to_string(), shift: true, ..Default::default() }
    }

    #[test]
    fn the_copy_cursor_is_a_block_in_the_theme_text_colour() {
        // The chat box cursor is `text.base` (OSC 12); copy mode draws the same colour itself.
        let a = with_lines(&["hello", "world"], 10);
        let mut buf = a.last_frame.clone().unwrap();
        a.draw_copy_cursor(&mut buf);
        let (x, y) = a.copy_mode.as_ref().unwrap().cursor;
        let base = a.theme().text.base.tui();
        assert_eq!(buf[(x, y)].bg, base, "the cursor block must be filled with text.base");
        assert_eq!(buf[(x, y)].fg, a.theme().background.base.tui(), "the glyph under it takes the background colour");
        assert!(!buf[(x, y)].modifier.contains(Modifier::REVERSED), "the cursor is a solid block, not an inverted cell");
    }

    #[test]
    fn the_copy_cursor_stays_visible_inside_a_visual_selection() {
        // A selection cell is `REVERSED`, so a block filled from the cell itself would vanish. The
        // cursor must still read as the cursor colour over the selection.
        let mut a = with_lines(&["hello", "world"], 10);
        press(&mut a, &["v", "k"]);
        let mut buf = a.last_frame.clone().unwrap();
        a.draw_selection(&mut buf);
        a.draw_copy_cursor(&mut buf);
        let (x, y) = a.copy_mode.as_ref().unwrap().cursor;
        let cell = &buf[(x, y)];
        assert_eq!(cell.bg, a.theme().text.base.tui(), "in visual mode the block keeps the cursor colour");
        assert_eq!(cell.fg, a.theme().background.base.tui(), "and the glyph stays readable on it");
        assert_ne!(cell.bg, ratatui::style::Color::Reset, "a Reset background would be invisible on the row");
    }

    #[test]
    fn visual_yank_copies_only_the_copy_area() {
        // 30 columns: the rail's text in 0..10, the chat in 10..30.
        let lines = [
            "RAIL rail chat alpha one 12345",
            "RAIL rail chat beta two 67890 ",
            "RAIL rail chat gamma three 42 ",
        ];
        let mut a = with_area(&lines, 30, Rect::new(10, 0, 20, 3));
        press(&mut a, &["v", "k", "k", "y"]);
        let text = copied().expect("nothing copied");
        assert!(text.contains("chat alpha one"), "the chat text is missing:\n{text}");
        assert!(text.contains("chat beta two"), "the chat text is missing:\n{text}");
        assert!(!text.contains("RAIL") && !text.contains("rail"), "the rail leaked into the copy:\n{text}");
    }

    #[test]
    fn copy_mode_on_home_targets_the_prompt_not_the_whole_frame() {
        let mut a = app();
        let _ = render_buf(&mut a, 80, 24);
        assert!(a.transcript_rect.is_empty(), "the Home route has no transcript");
        let prompt = a.prompt_rect;
        assert!(!prompt.is_empty(), "the Home route drew no prompt");
        a.enter_copy_mode();
        let cm = a.copy_mode.clone().expect("copy mode");
        assert_eq!(cm.area, prompt, "copy mode must target the prompt, not the frame");
    }

    #[test]
    fn enter_copy_mode_clamps_a_stale_rect_to_the_frame() {
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 80, 24);
        a.transcript_rect = Rect::new(60, 20, 40, 20);
        a.enter_copy_mode();
        let cm = a.copy_mode.clone().expect("copy mode");
        assert!(cm.area.right() <= 80, "area {:?} reaches past the frame width", cm.area);
        assert!(cm.area.bottom() <= 24, "area {:?} reaches past the frame height", cm.area);
    }

    #[test]
    fn entering_puts_the_cursor_at_the_bottom_left_and_clears_the_selection() {
        let mut a = with_lines(&["hello", "world"], 10);
        a.selection = Some(Selection { anchor: (0, 0), focus: (1, 0), dragged: true, active: false, bounds: None });
        a.enter_copy_mode();
        let cm = a.copy_mode.clone().expect("copy mode");
        assert_eq!(cm.cursor, (0, 1));
        assert_eq!(cm.area, Rect::new(0, 0, 10, 2));
        assert!(!cm.visual);
        assert!(cm.count.is_none());
        assert!(cm.search.is_none());
        assert!(a.selection.is_none());
    }

    #[test]
    fn leader_slash_enters_copy_mode() {
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 80, 24);
        let leader = a.keybinds.leader.clone();
        a.on_key(leader);
        a.on_key(Stroke::key("/"));
        assert!(a.copy_mode.is_some(), "leader / did not enter copy mode");
        let (hint, visual) = a.copy_mode_hint().expect("hint");
        assert!(hint.contains("COPY"), "{hint}");
        assert!(!visual);
    }

    #[test]
    fn visual_motions_then_yank_copy_a_multi_row_block() {
        let mut a = with_lines(&["hello world", "second line", "third"], 20);
        // Cursor starts at (0, 2); `v` is char-wise, so the block runs from column 0 of the first
        // line to column 0 of the last one, the way it does in vim.
        press(&mut a, &["v", "k", "k"]);
        // Changed deliberately for phase 96: a transcript visual selection lives in line space, so
        // it does not populate `App::selection` (the mouse-selection type). The assertion that
        // matters is that the mode is still selecting and that the yank spans the rows.
        assert!(a.copy_mode.as_ref().unwrap().visual, "still selecting");
        assert_eq!(a.copy_selected_line_count(), Some(3), "v then two k covers three lines");
        press(&mut a, &["y"]);
        assert!(a.copy_mode.is_none(), "y must leave copy mode");
        assert_eq!(copied().as_deref(), Some("hello world\nsecond line\nt"));
    }

    #[test]
    fn motions_clamp_at_the_area_edges() {
        let mut a = with_lines(&["abcdef", "ghijkl", "mnopqr"], 10);
        for _ in 0..10 {
            press(&mut a, &["h"]);
        }
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (0, 2));
        for _ in 0..10 {
            press(&mut a, &["k"]);
        }
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (0, 0));
        for _ in 0..10 {
            press(&mut a, &["l"]);
        }
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor.0, 9);
        for _ in 0..10 {
            press(&mut a, &["j"]);
        }
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor.1, 2);
    }

    #[test]
    fn zero_and_dollar_land_on_the_line_edges() {
        let mut a = with_lines(&["abc   ", "xy"], 10);
        press(&mut a, &["k"]);
        press(&mut a, &["$"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (2, 0), "$ is the last non-blank column");
        press(&mut a, &["l"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor.0, 3);
        press(&mut a, &["0"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor.0, 0, "0 is the first column");
    }

    #[test]
    fn a_count_prefix_multiplies_the_next_motion_only() {
        let mut a = with_lines(&["abcdefgh", "ij"], 10);
        press(&mut a, &["k"]);
        press(&mut a, &["3", "l"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor.0, 3);
        assert!(a.copy_mode.as_ref().unwrap().count.is_none());
        press(&mut a, &["l"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor.0, 4, "the count was cleared");
        // A non-motion key clears it too.
        press(&mut a, &["5", "v"]);
        assert!(a.copy_mode.as_ref().unwrap().count.is_none());
    }

    #[test]
    fn escape_exits_and_clears_the_selection() {
        let mut a = with_lines(&["abcdef", "ghijkl"], 10);
        press(&mut a, &["v", "k"]);
        // Phase 96: a transcript selection is line-space, so `App::selection` stays `None`; the mode
        // itself carries the visual state. Escape must clear both.
        assert!(a.copy_mode.as_ref().unwrap().visual);
        press(&mut a, &["escape"]);
        assert!(a.copy_mode.is_none());
        assert!(a.selection.is_none());
    }

    #[test]
    fn search_finds_a_forward_match_and_n_advances() {
        let mut a = with_lines(&["needle alpha", "beta needle", "needle gamma"], 20);
        press(&mut a, &["k", "k"]); // (0, 0)
        press(&mut a, &["/", "n", "e", "e", "d", "l", "e", "return"]);
        let cm = a.copy_mode.clone().unwrap();
        assert_eq!(cm.cursor, (5, 1), "the next occurrence, scanning forward and wrapping");
        assert_eq!(cm.query.as_deref(), Some("needle"));
        assert!(cm.search.is_none(), "the prompt closes on enter");
        press(&mut a, &["n"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (0, 2));
        a.on_key(shift_key("n"));
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (5, 1), "N goes back");
    }

    #[test]
    fn search_without_a_match_says_so_and_stays() {
        let mut a = with_lines(&["abcdef", "ghijkl"], 10);
        press(&mut a, &["/"]);
        press(&mut a, &["z", "z", "z", "return"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (0, 1));
        assert_eq!(a.toast.as_ref().map(|t| t.message.as_str()), Some("No match"));
    }

    #[test]
    fn gg_jumps_to_the_top_but_a_lone_g_does_not() {
        let mut a = with_lines(&["one", "two", "three"], 10);
        press(&mut a, &["g", "x"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (0, 2), "a lone g is a pending prefix");
        press(&mut a, &["g", "g"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (0, 0));
        a.on_key(shift_key("g"));
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (0, 2), "G is the bottom row");
    }

    #[test]
    fn copy_mode_swallows_keys_until_it_exits() {
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 80, 24);
        a.enter_copy_mode();
        assert!(a.prompt_active(), "the prompt has the focus");
        a.on_key(Stroke::key("j"));
        assert_eq!(a.editor.text, "", "j must not reach the prompt in copy mode");
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor.1, a.transcript_rect.bottom() - 1);
        a.on_key(Stroke::key("escape"));
        assert!(a.copy_mode.is_none());
        a.on_key(Stroke::key("j"));
        assert_eq!(a.editor.text, "j", "after escape the key types again");
    }

    #[test]
    fn the_footer_shows_the_mode_and_visual_state() {
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 80, 24);
        a.enter_copy_mode();
        let lines = render_buf(&mut a, 80, 24);
        let joined = (0..24)
            .map(|y| {
                let mut line = String::new();
                for x in 0..80 {
                    line.push_str(lines[(x, y)].symbol());
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("COPY"), "no copy-mode hint in the footer:\n{joined}");
        a.on_key(Stroke::key("v"));
        let lines = render_buf(&mut a, 80, 24);
        let joined = (0..24)
            .map(|y| {
                let mut line = String::new();
                for x in 0..80 {
                    line.push_str(lines[(x, y)].symbol());
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("VISUAL"), "no visual marker:\n{joined}");
    }

    // ---- Phase 96: a transcript selection spans the whole chat, not one screen ----

    /// The report, as a test: `v`, then `ctrl+u` several times into history, then `y` must copy text
    /// from **both** ends of the range — proving the selection did not die at the edge of the screen
    /// it started on.
    #[test]
    fn ctrl_u_then_yank_copies_lines_from_the_whole_chat() {
        let mut a = tall(500, 20, 40);
        a.on_key(shift_key("v"));
        let start = a.copy_line_range().expect("a line-space range").2;
        for _ in 0..30 {
            a.on_key(Stroke { name: "u".into(), ctrl: true, ..Default::default() });
        }
        let range = a.copy_line_range().expect("a line-space range");
        assert!(range.2 - range.0 >= 30, "ctrl+u must grow the selection by more than one screen: {range:?}");
        assert!(range.0 < start, "the anchor line moved with the cursor — the old bug");
        let covered = range.2 - range.0 + 1;
        press(&mut a, &["y"]);
        let text = copied().expect("nothing copied");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), covered, "the yank covers every line in the range");
        // The last line of the range sits on the live bottom, the first one 30+ lines up: the text
        // has to contain both, so the copy reached past one screen.
        assert!(lines.first().is_some_and(|l| l.starts_with("line ")), "no text from the top of the range: {text:?}");
        assert!(lines.last().is_some_and(|l| l.starts_with("line ")), "no text from the bottom of the range: {text:?}");
        let first_no: usize = lines.first().unwrap()[5..].trim().parse().expect("line number");
        let last_no: usize = lines.last().unwrap()[5..].trim().parse().expect("line number");
        assert!(last_no - first_no >= 30, "the copied text spans more than one screen: {first_no}..{last_no}");
    }

    /// A pure `k` walk: `v` then 30+ `k`, and the number of lines the selection covers keeps growing.
    /// Asserted in line space, because that is the contract; screen cells stop meaning anything once
    /// the view scrolls.
    #[test]
    fn a_long_k_walk_keeps_growing_the_selection() {
        let mut a = tall(500, 20, 40);
        a.on_key(shift_key("v"));
        let mut last = a.copy_selected_line_count().expect("a selection");
        assert_eq!(last, 1, "V alone selects just the cursor line");
        for i in 0..35 {
            a.on_key(Stroke::key("k"));
            let now = a.copy_selected_line_count().expect("a selection");
            assert!(now > last, "after {} k the selection still covers {} lines (was {})", i + 1, now, last);
            last = now;
        }
        assert_eq!(last, 36, "35 k after v covers 36 lines");
    }

    /// The contract this phase introduces: scrolling must not move the anchor. That re-anchor was
    /// the bug — it pinned the selection to the screen it started on, so the selection could never
    /// grow past one screen.
    #[test]
    fn scrolling_never_moves_the_anchor_line() {
        let mut a = tall(500, 20, 40);
        a.on_key(shift_key("v"));
        let anchor = a.copy_mode.as_ref().and_then(|c| c.t_anchor).expect("an anchor");
        let start = a.copy_line_range().expect("a selection");
        assert_eq!(anchor.0, start.2, "V anchors on the cursor line");
        for i in 0..25 {
            a.on_key(Stroke::key("k"));
            let cm = a.copy_mode.as_ref().expect("copy mode");
            assert_eq!(cm.t_anchor, Some(anchor), "the anchor must not move on scroll ({i} k)");
            // The ordered range still starts at the anchor while the cursor walks up into history.
            let range = a.copy_line_range().expect("a selection");
            assert_eq!(range.2, anchor.0, "the anchor is still the bottom of the range");
            assert_eq!(range.0, anchor.0 - (i + 1), "each k grows the range one line upwards");
        }
        assert!(from_bottom(&a) > 0, "the view really did scroll");
    }

    /// The highlight stays inside the copy area: after scrolling the cursor to the top of the pane,
    /// every reversed cell of a frame is inside `cm.area` — never in the rail beside it, never below
    /// it. Modeled on the pane-bounds tests in `selection.rs`.
    #[test]
    fn the_highlight_never_paints_outside_the_copy_area() {
        // 30 columns: "rail" text in 0..10, the chat in 10..30; the copy area is the chat only.
        let lines: Vec<String> = (0..24).map(|i| format!("rail{i:02} chat line {i:03} ...............")).collect();
        let mut a = with_area(&lines.iter().map(|s| s.as_str()).collect::<Vec<_>>(), 30, Rect::new(10, 0, 20, 24));
        a.transcript_lines = 24;
        press(&mut a, &["v"]);
        for _ in 0..20 {
            a.on_key(Stroke::key("k"));
        }
        let mut buf = a.last_frame.clone().expect("a frame");
        a.draw_copy_mode_selection(&mut buf);
        let area = a.copy_mode.as_ref().unwrap().area;
        let mut painted = 0;
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                if !buf[(x, y)].modifier.contains(Modifier::REVERSED) {
                    continue;
                }
                painted += 1;
                assert!(
                    x >= area.x && x < area.right() && y >= area.y && y < area.bottom(),
                    "({x}, {y}) is outside the copy area {area:?} and must not be highlighted"
                );
            }
        }
        assert!(painted > 0, "the selection must actually paint something");
    }

    /// Search walks the rendered transcript lines, not the screen: a match above the visible window
    /// is found and the view scrolls to it.
    #[test]
    fn search_on_the_transcript_finds_a_line_above_the_window() {
        let mut a = tall(500, 20, 40);
        press(&mut a, &["/", "l", "i", "n", "e", " ", "0", "0", "1", "return"]);
        let cm = a.copy_mode.as_ref().expect("copy mode");
        let (line, col) = cm.t_focus.expect("a focus");
        assert_eq!(line, 1, "the match is line 001, far above the 20-row window");
        assert_eq!(col, 0, "and it lands on the match's own column");
        assert!(from_bottom(&a) > 400, "the view scrolled up to show it");
        let (offset, _, area) = a.transcript_window().expect("a window");
        assert!(line >= offset && line < offset + area.height as usize, "the cursor's line is on screen");
    }

    /// `w` on the transcript walks words and steps to the next line when the current one runs out,
    /// so it keeps working through a scrolled view. `b` walks back.
    #[test]
    fn w_and_b_walk_words_across_a_line_boundary() {
        let mut a = with_lines(&["alpha beta", "gamma delta"], 20);
        press(&mut a, &["k"]); // start on the first line
        press(&mut a, &["w"]);
        assert_eq!(a.copy_mode.as_ref().unwrap().cursor, (6, 0), "w is the next word start");
        press(&mut a, &["w"]);
        let (line, col) = a.copy_mode.as_ref().and_then(|c| c.t_focus).expect("a focus");
        assert_eq!((line, col), (1, 0), "past the end, w steps to the next line");
        press(&mut a, &["b"]);
        let (line, col) = a.copy_mode.as_ref().and_then(|c| c.t_focus).expect("a focus");
        assert_eq!((line, col), (0, 6), "b walks back to the previous word");
    }

    /// The selection covers a partial first line (from its anchor column through the pane edge) and
    /// a partial last line (pane left edge through the focus column).
    #[test]
    fn a_whole_line_selection_yanks_the_full_rows() {
        let mut a = with_lines(&["alpha", "beta", "gamma"], 10);
        a.on_key(shift_key("v"));
        assert_eq!(a.copy_selected_line_count(), Some(1));
        let text = a.copy_transcript_text().expect("text");
        assert_eq!(text, "gamma", "V on the last line selects it whole");
        press(&mut a, &["k", "k"]);
        assert_eq!(a.copy_transcript_text().unwrap(), "alpha\nbeta\ngamma");
    }

    /// `v` is char-wise: a block that ends on a column copies up to that column on its last line.
    /// `V` is line-wise: it copies the rows whole. The two must not be conflated — that was the
    /// difference between `t` and `third` in the block test above.
    #[test]
    fn char_wise_and_line_wise_selections_differ_on_the_last_line() {
        let lines = ["hello world", "second line", "third"];
        let mut a = with_lines(&lines, 20);
        press(&mut a, &["v", "k", "k"]);
        assert_eq!(a.copy_transcript_text().as_deref(), Some("hello world\nsecond line\nt"), "v stops at the cursor column");

        let mut b = with_lines(&lines, 20);
        b.on_key(shift_key("v"));
        press(&mut b, &["k", "k"]);
        assert_eq!(b.copy_transcript_text().as_deref(), Some("hello world\nsecond line\nthird"), "V copies whole rows");
    }

    /// `V` is a toggle in vim: pressing it again leaves visual mode, and `v` after `V` narrows the
    /// same block back to char-wise without dropping the anchor line.
    #[test]
    fn line_wise_visual_toggles_and_v_narrows_it_again() {
        let mut a = with_lines(&["alpha", "beta", "gamma"], 10);
        a.on_key(shift_key("v"));
        assert!(a.copy_mode.as_ref().is_some_and(|c| c.visual && c.t_linewise));
        a.on_key(shift_key("v"));
        assert!(a.copy_mode.as_ref().is_some_and(|c| !c.visual && !c.t_linewise), "V toggles visual off");
        a.on_key(shift_key("v"));
        press(&mut a, &["k"]);
        let anchor = a.copy_mode.as_ref().and_then(|c| c.t_anchor).expect("anchor");
        press(&mut a, &["v"]);
        let cm = a.copy_mode.as_ref().expect("copy mode");
        assert!(cm.visual, "v keeps selecting");
        assert!(!cm.t_linewise, "v narrows the block to char-wise");
        assert_eq!(cm.t_anchor, Some(anchor), "the anchor line survives the switch");
    }
}
