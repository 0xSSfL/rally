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
        let pick = if !self.transcript_rect.is_empty() {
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
        self.copy_mode = Some(CopyMode { cursor, area, anchor: cursor, ..Default::default() });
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
            if s.name == "c" {
                self.exit_copy_mode();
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
        let a = match self.copy_mode.as_ref() {
            Some(cm) => cm.area,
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
            "j" | "down" => self.copy_move_to(cx, cy.saturating_add(n)),
            "k" | "up" => self.copy_move_to(cx, cy.saturating_sub(n)),
            "0" | "home" => self.copy_move_to(0, cy),
            "$" | "end" => {
                let end = self.copy_grid().map(|g| Self::copy_row_end(&g, cy)).unwrap_or(0);
                self.copy_move_to(end, cy);
            }
            "w" => self.copy_word(true),
            "b" => self.copy_word(false),
            "pageup" => self.copy_move_to(cx, cy.saturating_sub(h.saturating_mul(n).max(1))),
            "pagedown" => self.copy_move_to(cx, cy.saturating_add(h.saturating_mul(n).max(1))),
            "g" if s.shift => self.copy_move_to(cx, h.saturating_sub(1)),
            "g" => {
                if was_g {
                    self.copy_move_to(0, 0);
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
