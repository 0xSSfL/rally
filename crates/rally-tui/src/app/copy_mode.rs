//! Keyboard copy mode (`copy.mode`): vim-style motions over the last rendered frame with a visible
//! cursor, a visual selection, a `/` search and `y` to copy. The keyboard-only counterpart of the
//! mouse selection in `selection.rs`, and it reuses that module's `Selection` for the highlight and
//! the copy path.

use super::App;
use super::selection::Selection;
use crate::keymap::Stroke;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyMode {
    /// Absolute screen cell of the cursor.
    pub cursor: (u16, u16),
    /// The region the cursor is clamped to.
    pub area: Rect,
    /// The visual selection's fixed end (set when `v`/`V` turns visual on).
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
}

impl App {
    /// `<leader>/`: start copy mode over the transcript, the prompt on the Home route, or the whole
    /// frame when neither has been drawn yet.
    pub fn enter_copy_mode(&mut self) {
        self.selection = None;
        let frame = self.last_frame.as_ref().map(|b| b.area).unwrap_or(Rect::new(0, 0, self.size.0.max(1), self.size.1.max(1)));
        // The chat first. On the Home route there is no transcript and the prompt is the only
        // content, so falling back to the whole frame would put the logo, the footer and any dialog
        // under the selection as well.
        let transcript = !self.transcript_rect.is_empty();
        let pick = if transcript {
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
        self.info("Copy mode: v select · y copy · esc quit");
        self.dirty = true;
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
        let (cx, cy) = {
            let cm = self.copy_mode.as_ref().unwrap();
            ((cm.cursor.0 - a.x) as usize, (cm.cursor.1 - a.y) as usize)
        };
        let (w, h) = (a.width as usize, a.height as usize);
        match key {
            "h" | "left" => self.copy_move_to(cx.saturating_sub(n), cy),
            "l" | "right" => self.copy_move_to(cx.saturating_add(n), cy),
            "j" | "down" => {
                if is_transcript {
                    self.copy_move_vertical(n, false);
                } else {
                    self.copy_move_to(cx, cy.saturating_add(n));
                }
            }
            "k" | "up" => {
                if is_transcript {
                    self.copy_move_vertical(n, true);
                } else {
                    self.copy_move_to(cx, cy.saturating_sub(n));
                }
            }
            "0" | "home" => self.copy_move_to(0, cy),
            "$" | "end" => {
                let end = self.copy_grid().map(|g| Self::copy_row_end(&g, cy)).unwrap_or(0);
                self.copy_move_to(end, cy);
            }
            "w" => self.copy_word(true),
            "b" => self.copy_word(false),
            "pageup" => {
                let delta = h.saturating_mul(n).max(1);
                if is_transcript {
                    self.copy_move_vertical(delta, true);
                } else {
                    self.copy_move_to(cx, cy.saturating_sub(delta));
                }
            }
            "pagedown" => {
                let delta = h.saturating_mul(n).max(1);
                if is_transcript {
                    self.copy_move_vertical(delta, false);
                } else {
                    self.copy_move_to(cx, cy.saturating_add(delta));
                }
            }
            "g" if s.shift => {
                if is_transcript {
                    self.copy_g_bottom();
                } else {
                    self.copy_move_to(cx, h.saturating_sub(1));
                }
            }
            "g" => {
                if was_g {
                    if is_transcript {
                        self.copy_g_top();
                    } else {
                        self.copy_move_to(0, 0);
                    }
                } else if let Some(cm) = self.copy_mode.as_mut() {
                    cm.pending_g = true;
                }
            }
            "v" if s.shift => {
                let end = self.copy_grid().map(|g| Self::copy_row_end(&g, cy)).unwrap_or(0);
                if let Some(cm) = self.copy_mode.as_mut() {
                    cm.visual = true;
                    cm.anchor = (a.x, cm.cursor.1);
                    cm.cursor = (a.x + end as u16, cm.cursor.1);
                }
                self.copy_sync_visual();
                self.dirty = true;
            }
            "v" => {
                if let Some(cm) = self.copy_mode.as_mut() {
                    cm.visual = !cm.visual;
                    if cm.visual {
                        cm.anchor = cm.cursor;
                    }
                }
                self.copy_sync_visual();
                self.dirty = true;
            }
            "y" | "return" => {
                let visual = self.copy_mode.as_ref().is_some_and(|c| c.visual);
                if visual {
                    self.copy_selection();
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
        let _ = w;
        true
    }

    fn copy_take_count(&mut self) -> usize {
        self.copy_mode.as_mut().and_then(|c| c.count.take()).unwrap_or(1).max(1)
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

    /// Neovim-like vertical motion through the transcript: move `n` lines, scrolling the view by one
    /// line at a time when the cursor reaches an edge. `up` means `k`/older; `down` means `j`/newer.
    ///
    /// Scrolling goes through `App::scroll`, so it keeps `max`/`nav_slack` clamping and the
    /// `fetch_older` trigger. When a scroll is clamped (top/bottom of history), the cursor stays at
    /// the edge instead of moving into nowhere.
    ///
    /// Visual-mode rule: any scroll re-anchors the selection to the current cursor. Copy mode selects
    /// cells in the last rendered frame; after a scroll those cells show different text, so keeping an
    /// old anchor would silently select content the user never saw. Re-anchoring keeps the selection
    /// honest and on screen; `Selection::bounds` still confines the copy to the transcript pane.
    fn copy_move_vertical(&mut self, n: usize, up: bool) {
        let Some(cm) = self.copy_mode.as_ref() else { return };
        if !cm.transcript {
            return;
        }
        let h = cm.area.height as usize;
        if h == 0 {
            return;
        }
        let mut moved = 0usize;
        while moved < n {
            let Some(cm) = self.copy_mode.as_ref() else { return };
            let a = cm.area;
            let h = a.height as usize;
            if h == 0 {
                return;
            }
            let cx = (cm.cursor.0 - a.x) as usize;
            let cy = (cm.cursor.1 - a.y) as usize;
            if up {
                if cy > 0 {
                    // Move inside the visible area.
                    let step = (n - moved).min(cy);
                    self.copy_move_to(cx, cy - step);
                    moved += step;
                } else {
                    // Top edge: scroll the transcript up by one line and keep the cursor pinned to
                    // the top row, same visual column. `scroll` clamps and fetches older messages.
                    let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
                    let before = self.views.get(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
                    self.scroll(true, 1);
                    let after = self.views.get(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
                    if after == before {
                        // Cannot scroll further up; cursor stays at the edge.
                        break;
                    }
                    self.copy_pin_after_scroll(true);
                    moved += 1;
                }
            } else if cy + 1 < h {
                let step = (n - moved).min(h.saturating_sub(1) - cy);
                self.copy_move_to(cx, cy + step);
                moved += step;
            } else {
                let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
                let before = self.views.get(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
                self.scroll(false, 1);
                let after = self.views.get(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
                if after == before {
                    break;
                }
                self.copy_pin_after_scroll(false);
                moved += 1;
            }
        }
    }

    /// Scroll `n` lines without caring about the cursor's distance from an edge: the view moves and
    /// the cursor keeps its row inside the area, so `ctrl+d`/`ctrl+u` read like the app's own
    /// half-page keys instead of a sequence of `j`s. Clamped at both ends of the history.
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
        let Some(sid) = self.session_id().map(|s| s.to_string()) else { return };
        let before = self.views.get(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
        self.scroll(up, n);
        let after = self.views.get(&sid).map(|v| v.scroll_from_bottom).unwrap_or(0);
        // The view may have moved less than asked (the top or the live bottom); pinning the cursor to
        // its edge row keeps it inside the frame either way.
        let moved = after.abs_diff(before);
        if moved > 0 {
            self.copy_pin_after_scroll(up);
        }
    }

    /// After a transcript scroll, keep the cursor on the same visual edge row and column. Re-anchor
    /// visual selection so it never refers to off-screen text (see `copy_move_vertical` comment).
    fn copy_pin_after_scroll(&mut self, up: bool) {
        let Some(cm) = self.copy_mode.as_mut() else { return };
        let a = cm.area;
        let x = cm.cursor.0.min(a.right().saturating_sub(1)).max(a.x);
        let y = if up { a.y } else { a.bottom().saturating_sub(1) };
        cm.cursor = (x, y);
        cm.pending_g = false;
        if cm.visual {
            // A scroll changed the text under the selection; re-anchor at the cursor so the selection
            // remains an on-screen range the user can see and intentionally copy.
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
            let slack = self.views.get(&sid).map(|v| v.nav_slack).unwrap_or(0);
            let max = self.transcript_lines.saturating_sub(self.transcript_rect.height as usize + slack);
            let v = self.view(&sid);
            v.scroll_from_bottom = max;
            v.nav_slack = 0;
            if let Some(cm) = self.copy_mode.as_mut() {
                let x = cm.cursor.0;
                cm.cursor = (x.min(cm.area.right().saturating_sub(1)).max(cm.area.x), cm.area.y);
                cm.pending_g = false;
            }
            self.copy_sync_visual();
            self.dirty = true;
        }
    }

    fn copy_g_bottom(&mut self) {
        // G: return to live bottom (scroll_from_bottom == 0)
        if let Some(sid) = self.session_id().map(|s| s.to_string()) {
            self.view(&sid).scroll_from_bottom = 0;
            self.view(&sid).nav_slack = 0;
            // Move cursor to bottom row
            if let Some(cm) = self.copy_mode.as_mut() {
                let x = cm.cursor.0;
                let bottom_y = cm.area.bottom().saturating_sub(1);
                cm.cursor = (x.min(cm.area.right().saturating_sub(1)).max(cm.area.x), bottom_y);
                cm.pending_g = false;
            }
            self.copy_sync_visual();
            self.dirty = true;
        }
    }

    /// Visual mode keeps `App::selection` in step with the cursor, `dragged` so the highlight paints
    /// and `y` finds text (`draw_selection` and `copy_selection` both require it).
    fn copy_sync_visual(&mut self) {
        let Some(cm) = self.copy_mode.as_ref() else { return };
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

    /// Move to the next (forward) or previous occurrence of `query` in the frame, from the cursor,
    /// wrapping once inside the area. Plain case-insensitive substring, no regex.
    fn copy_search(&mut self, query: &str, forward: bool) -> bool {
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
}

#[cfg(test)]
mod tests {
    use super::super::tests::{app, render_buf, session};
    use super::*;
    use crate::keymap::Stroke;

    /// A hand-built frame: `lines` at the top-left of a `w`-wide buffer.
    fn frame(lines: &[&str], w: u16) -> Buffer {
        let h = lines.len() as u16;
        let mut b = Buffer::empty(Rect::new(0, 0, w, h));
        for (y, line) in lines.iter().enumerate() {
            for (x, ch) in line.chars().enumerate() {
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
    fn with_area(lines: &[&str], w: u16, area: Rect) -> App {
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 80, 24);
        a.last_frame = Some(frame(lines, w));
        a.transcript_rect = area;
        a.enter_copy_mode();
        a
    }

    fn press(a: &mut App, keys: &[&str]) {
        for k in keys {
            a.on_key(Stroke::key(k));
        }
    }

    /// A copy-mode app over a transcript far taller than the screen, starting on the last row (the
    /// live bottom) so `k` has history above it to walk into. `transcript_lines` and
    /// `transcript_rect` have to agree, because `scroll` clamps against both.
    fn tall(total: usize, rows: u16, w: u16) -> App {
        let text: Vec<String> = (0..rows).map(|i| format!("line {i:03}")).collect();
        let refs: Vec<&str> = text.iter().map(|s| s.as_str()).collect();
        let mut a = with_lines(&refs, w);
        a.transcript_rect = Rect::new(0, 0, w, rows);
        a.transcript_lines = total;
        let sid = a.session_id().map(|s| s.to_string()).expect("session");
        a.views.entry(sid).or_default().scroll_from_bottom = 0;
        a.enter_copy_mode();
        a
    }

    /// How far the view is scrolled from the live bottom.
    fn from_bottom(a: &App) -> usize {
        let sid = a.session_id().expect("session");
        a.views.get(sid).map(|v| v.scroll_from_bottom).unwrap_or(0)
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
        // Cursor starts at (0, 2); v then two rows up selects (0,0)..(0,2).
        press(&mut a, &["v", "k", "k"]);
        assert!(a.selection.is_some());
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
        assert!(a.selection.is_some());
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
}
