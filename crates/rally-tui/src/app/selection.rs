//! Mouse text selection and copy (`src/util/selection.ts`, spec §5.15): drag to select over the
//! rendered screen, copy-on-select (`terminal.copy = "select"`) or right-click copy (`"manual"`).

use super::App;
use crate::keymap::Stroke;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (u16, u16),
    pub focus: (u16, u16),
    /// The pointer moved since the button went down (not a fresh cell selection).
    pub dragged: bool,
    /// The left button is still down.
    pub active: bool,
    /// The only region this selection may paint or extract text from. A message navigation
    /// (`alt+↑`) selects the transcript pane and a mouse drag the pane it started in, so the rows
    /// between its ends never reach a neighbouring pane (the rail, the terminal, the sidebar);
    /// only a selection over no pane at all (a dialog, a non-session route) leaves this `None`.
    pub bounds: Option<Rect>,
}

impl Selection {
    /// Ordered `(start, end)` in reading order; `end` is inclusive.
    pub fn range(&self) -> ((u16, u16), (u16, u16)) {
        let a = (self.anchor.1, self.anchor.0);
        let b = (self.focus.1, self.focus.0);
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        ((s.1, s.0), (e.1, e.0))
    }

    pub fn contains(&self, x: u16, y: u16) -> bool {
        self.columns(y).is_some_and(|(from, to)| x >= from && x <= to)
    }

    /// The columns this selection covers on row `y`, or `None` when the row is outside it.
    /// A row strictly between the ends spans edge to edge — that is what makes a mouse drag across
    /// rows select whole rows — but only within [`Self::bounds`] when the selection has them, so a
    /// navigation selection (`alt+↑`) never reaches past the transcript into the left rail.
    fn columns(&self, y: u16) -> Option<(u16, u16)> {
        let ((x0, y0), (x1, y1)) = self.range();
        if y < y0 || y > y1 {
            return None;
        }
        let from = if y == y0 { x0 } else { 0 };
        let to = if y == y1 { x1 } else { u16::MAX };
        match self.bounds.filter(|b| !b.is_empty()) {
            Some(b) => {
                if y < b.y || y >= b.bottom() {
                    return None;
                }
                let (from, to) = (from.max(b.x), to.min(b.right().saturating_sub(1)));
                (from <= to).then_some((from, to))
            }
            None => Some((from, to)),
        }
    }

    /// Selected text from a rendered buffer: rows joined with `\n`, trailing blanks trimmed.
    pub fn text(&self, buf: &Buffer) -> String {
        let area = buf.area;
        let ((_, y0), (_, y1)) = self.range();
        let mut rows = Vec::new();
        for y in y0..=y1.min(area.bottom().saturating_sub(1)) {
            // A row the selection does not reach (outside its bounds) contributes nothing.
            let Some((from, to)) = self.columns(y) else {
                rows.push(String::new());
                continue;
            };
            let mut line = String::new();
            let mut x = from.max(area.x);
            let to = to.min(area.right().saturating_sub(1));
            while x <= to {
                let sym = buf[(x, y)].symbol();
                line.push_str(if sym.is_empty() { "" } else { sym });
                x += 1;
            }
            rows.push(line.trim_end().to_string());
        }
        rows.join("\n")
    }
}

impl App {
    pub fn selection_text(&self) -> Option<String> {
        let s = self.selection.as_ref()?;
        if !s.dragged {
            return None;
        }
        let text = s.text(self.last_frame.as_ref()?);
        if text.trim().is_empty() { None } else { Some(text) }
    }

    /// `copy()`: write the selection to the clipboard; never clears it. A selection over the focused
    /// prompt copies its pasted texts instead of their `[Pasted ~N lines]` placeholders (`getClipboardText`):
    /// within the prompt's text, by position, the pastes that lie wholly inside it (2.3.0, #63275); a selection
    /// that also covers something else, by label.
    pub fn copy_selection(&mut self) -> bool {
        let Some(mut text) = self.selection_text() else { return false };
        if let Some((a, b)) = self.selection_prompt_range() {
            text = self.editor.expand_tracked(a, b);
        } else if self.selection_in_prompt() {
            text = crate::state::expand_pasted_text_placeholders(&text, &self.editor.info().pasted);
        }
        if crate::clipboard::write(&text) {
            self.info("Copied to clipboard");
        } else {
            self.toast(super::Toast::new("error", "Failed to copy to clipboard"));
        }
        true
    }

    /// The prompt's text area while it shows text: (left column, top row, wrap width, first layout row shown,
    /// rows shown), as `prompt_lines` lays it out.
    fn prompt_text_area(&self) -> Option<(u16, u16, usize, usize, usize)> {
        let r = self.prompt_rect;
        if r.width == 0 || r.height == 0 || self.editor.is_empty() {
            return None;
        }
        let padx = if self.size.0 < 44 { 1 } else { 2 };
        let inner = (r.width as usize).saturating_sub(1 + padx * 2).max(1);
        let max_h = 6.max(self.size.1 as usize / 3);
        let rows = self.editor.layout(inner).len();
        let (crow, _) = self.editor.cursor_pos(inner);
        let start = (crow + 1).saturating_sub(max_h).min(rows.saturating_sub(1));
        let shown = rows.saturating_sub(start).min(max_h).min((r.height as usize).saturating_sub(1));
        Some((r.x + 1 + padx as u16, r.y + 1, inner, start, shown))
    }

    /// The selection as a byte range of the prompt's text, when it lies wholly within the prompt's text area
    /// (the textarea's own selection).
    fn selection_prompt_range(&self) -> Option<(usize, usize)> {
        let s = self.selection.as_ref().filter(|s| s.dragged)?;
        if !self.dialogs.is_empty() || self.right_focus {
            return None;
        }
        let (x0, y0, inner, start, shown) = self.prompt_text_area()?;
        let ((sx, sy), (ex, ey)) = s.range();
        let inside = |x: u16, y: u16| x >= x0 && (x as usize) < x0 as usize + inner && y >= y0 && ((y - y0) as usize) < shown;
        if !inside(sx, sy) || !inside(ex, ey) {
            return None;
        }
        let layout = self.editor.layout(inner);
        // Byte offset of a cell: the start of the grapheme it shows, or past it for the selection's inclusive end.
        let offset = |x: u16, y: u16, end: bool| -> usize {
            let (ls, le) = layout[start + (y - y0) as usize];
            let col = (x - x0) as usize;
            let mut at = 0;
            for (i, g) in unicode_segmentation::UnicodeSegmentation::grapheme_indices(&self.editor.text[ls..le], true) {
                let w = crate::util::locale::width(g);
                if col < at + w.max(1) {
                    return ls + if end { i + g.len() } else { i };
                }
                at += w;
            }
            le
        };
        let (a, b) = (offset(sx, sy, false), offset(ex, ey, true));
        (a < b).then_some((a, b))
    }

    /// The selection covers the prompt, and the prompt has the focus.
    fn selection_in_prompt(&self) -> bool {
        let Some(s) = &self.selection else { return false };
        let r = self.prompt_rect;
        if r.width == 0 || r.height == 0 || !self.dialogs.is_empty() || self.right_focus {
            return false;
        }
        let ((_, y0), (_, y1)) = s.range();
        y0 < r.bottom() && y1 >= r.y
    }

    pub fn clear_selection(&mut self) -> bool {
        let had = self.selection_text().is_some();
        self.selection_from_nav = false;
        if self.selection.take().is_some() {
            self.dirty = true;
        }
        had
    }

    fn copy_on_select(&self) -> bool {
        self.config.copy_mode() == "select"
    }

    /// Left button down: start a new (empty) selection.
    pub fn selection_down(&mut self, x: u16, y: u16) {
        self.selection_from_nav = false;
        // The pane is decided once, at button-down: the pointer may cross panes during the drag and
        // the frame's rects may change under it, but the drag belongs to the pane it started in.
        let bounds = self.pane_bounds_at(x, y);
        self.selection = Some(Selection { anchor: (x, y), focus: (x, y), dragged: false, active: true, bounds });
    }

    /// The one region a drag anchored at `(x, y)` may paint and copy: the pane that point is in.
    /// Each pane is its own selection space, so a chat drag never sweeps the terminal, the diff
    /// panel, the sidebar or the rail (and the reverse). `None` means no region applies — no
    /// session on screen, or a modal dialog, whose selection keeps working across the frame.
    fn pane_bounds_at(&self, x: u16, y: u16) -> Option<Rect> {
        if !self.dialogs.is_empty() {
            return None;
        }
        let inside = |r: &Rect| !r.is_empty() && x >= r.x && x < r.right() && y >= r.y && y < r.bottom();
        // `terminal_rect` is only assigned by the pane branches, so it is stale once no pane is
        // open: the predicate, not the rect, says whether a right pane is really on screen.
        let right_open = self.terminal_dock_visible() || self.active_panel().is_some();
        if right_open && inside(&self.terminal_rect) {
            // A drag in a split pane copies that pane only. A divider anchor belongs to
            // the nearest pane, never to the whole dock.
            if self.active_panel().is_none() && !self.terminal_pane_rects.is_empty() {
                if let Some((_, r)) = self.terminal_pane_rects.iter().find(|(_, r)| inside(r)) {
                    return Some(super::terminal::pane_content_rect(*r));
                }
                if let Some((_, r)) = self.terminal_pane_rects.iter().min_by_key(|(_, r)| {
                    let cx = r.x as i32 + r.width as i32 / 2;
                    let cy = r.y as i32 + r.height as i32 / 2;
                    (cx - x as i32).abs() + (cy - y as i32).abs()
                }) {
                    return Some(super::terminal::pane_content_rect(*r));
                }
            }
            return Some(self.terminal_rect);
        }
        if inside(&self.sidebar_rect) {
            return Some(self.sidebar_rect);
        }
        let area = self.session_rect;
        if area.is_empty() {
            // No session on screen (home, plugin route): nothing to clamp to, as before.
            return None;
        }
        if x < area.x {
            // The rail: the columns left of the session's content, on the session's rows.
            let rail = Rect::new(0, area.y, area.x, area.height);
            return (!rail.is_empty()).then_some(rail);
        }
        // The chat: the session's content minus whatever is docked on its right. A docked sidebar
        // is as much its own pane as the terminal/diff panel, so a chat drag stops before it too.
        let mut right = area.right();
        if right_open {
            right = right.min(self.terminal_rect.x);
        }
        if !self.sidebar_rect.is_empty() {
            right = right.min(self.sidebar_rect.x);
        }
        let chat = Rect::new(area.x, area.y, right.saturating_sub(area.x), area.height);
        (!chat.is_empty()).then_some(chat)
    }

    /// Left drag: extend the selection. Returns true when a selection is being dragged.
    pub fn selection_drag(&mut self, x: u16, y: u16) -> bool {
        let Some(s) = self.selection.as_mut().filter(|s| s.active) else { return false };
        if (x, y) != s.focus || s.dragged {
            s.focus = (x, y);
            s.dragged = true;
            self.dirty = true;
        }
        true
    }

    /// Left button up. Returns true when the release ended a drag selection (and was consumed).
    pub fn selection_up(&mut self, x: u16, y: u16) -> bool {
        let Some(s) = self.selection.as_mut() else { return false };
        s.active = false;
        if !s.dragged {
            self.selection = None;
            return false;
        }
        s.focus = (x, y);
        if self.copy_on_select() {
            self.copy_selection();
        }
        self.dirty = true;
        true
    }

    /// Right button down in manual mode copies the selection and swallows the event.
    pub fn selection_right_down(&mut self) -> bool {
        if self.copy_on_select() || self.selection_text().is_none() {
            return false;
        }
        self.copy_selection();
        true
    }

    /// `handleSelectionKey`: keys while a selection exists. Returns true when consumed.
    pub fn text_selection_key(&mut self, s: &Stroke) -> bool {
        if self.selection.is_none() {
            return false;
        }
        // A selection made by message navigation (`alt+↑`) copies on `y`, with no drag and no copy
        // mode. A mouse selection keeps its own copy paths, and `y` typed into the prompt is
        // untouched because `selection_from_nav` is false there.
        if s.name == "y" && !s.ctrl && !s.meta && !s.super_ && self.selection_from_nav {
            self.selection_from_nav = false;
            self.copy_selection();
            self.selection = None;
            return true;
        }
        if s.ctrl && s.name == "c" {
            if self.copy_on_select() {
                self.clear_selection();
                return false;
            }
            if self.copy_selection() {
                return true;
            }
            self.clear_selection();
            return false;
        }
        if s.name == "escape" && !s.ctrl {
            return self.clear_selection();
        }
        self.clear_selection();
        false
    }

    pub fn draw_selection(&self, buf: &mut Buffer) {
        let Some(s) = self.selection.as_ref().filter(|s| s.dragged) else { return };
        let area = buf.area;
        let ((_, y0), (_, y1)) = s.range();
        for y in y0..=y1.min(area.bottom().saturating_sub(1)) {
            for x in area.x..area.right() {
                if s.contains(x, y) {
                    let cell = &mut buf[(x, y)];
                    cell.modifier.insert(Modifier::REVERSED);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::perf::{long_session, perf_app};
    use super::super::tests::{app, render_buf, session};
    use super::*;
    use crate::keymap::Stroke;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    /// An app with a session, drawn once so the transcript, its marks and the rect are real.
    /// An app with a long session, drawn once so the transcript, its marks and the rect are real.
    fn drawn() -> (App, Terminal<TestBackend>) {
        let mut a = perf_app();
        let _ = long_session(&mut a, 20);
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        a.transcript_complete();
        term.draw(|f| a.draw(f)).unwrap();
        (a, term)
    }

    fn alt(name: &str) -> Stroke {
        Stroke { name: name.to_string(), meta: true, ..Default::default() }
    }

    fn alt_shift(name: &str) -> Stroke {
        Stroke { name: name.to_string(), meta: true, shift: true, ..Default::default() }
    }

    /// An app with the left rail on screen (vertical tabs), drawn twice like [`drawn`], so the
    /// rail, the transcript and the transcript's rect are all real. This is the frame the leak was
    /// reported on: a left panel beside the chat.
    fn railed() -> (App, Terminal<TestBackend>) {
        let mut a = perf_app();
        a.config = crate::config::Config::from_value(serde_json::json!({
            "tabs": { "mode": "on", "layout": "vertical" },
            "animations": false,
        }));
        let sid = long_session(&mut a, 20);
        a.set_tabs(&[&sid]);
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        a.transcript_complete();
        term.draw(|f| a.draw(f)).unwrap();
        (a, term)
    }

    fn reversed(buf: &Buffer, x: u16, y: u16) -> bool {
        buf[(x, y)].modifier.contains(Modifier::REVERSED)
    }

    /// The rows of the buffer restricted to `cols`, trimmed, as `Selection::text` joins them.
    fn slice(buf: &Buffer, cols: std::ops::Range<u16>, rows: std::ops::RangeInclusive<u16>) -> String {
        rows.map(|y| {
            let mut line = String::new();
            for x in cols.clone().filter(|x| *x < buf.area.right()) {
                line.push_str(buf[(x, y)].symbol());
            }
            line.trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
    }

    #[test]
    fn a_nav_selection_never_paints_the_left_rail() {
        let (mut a, mut term) = railed();
        let r = a.transcript_rect;
        assert!(r.x > 0 && r.width > 0, "the fixture needs a left rail beside the transcript: {r:?}");
        assert!(a.navigate_message("session.message.previous"));
        let s = a.selection.clone().expect("a nav selection");
        assert!(s.focus.1 >= s.anchor.1 + 2, "a middle row is what used to leak: {s:?}");
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer();
        for y in s.anchor.1..=s.focus.1 {
            for x in 0..r.x {
                assert!(!reversed(buf, x, y), "({x}, {y}) is left of the transcript at {} and must not be highlighted", r.x);
            }
            assert!(reversed(buf, r.x, y), "row {y} of the transcript is still highlighted");
        }
    }

    /// The same guarantee, but driven by the real `alt+up` stroke through `App::on_key`, so the whole
    /// chain is exercised: key binding → `dispatch` → `session.message.previous` → `navigate_message`
    /// → `select_navigated_message` → `Selection::bounds`. Constructing a `Selection` by hand (the
    /// tests above) skips every link of it, so a dropped `bounds:` line or a rebind still passed.
    #[test]
    fn pressing_alt_up_selects_only_the_transcript_and_never_the_rail() {
        let (mut a, mut term) = railed();
        let r = a.transcript_rect;
        assert!(r.x > 0 && r.width > 0 && r.height > 0, "the fixture needs a left rail beside a laid-out transcript: {r:?}");
        // The stroke really is the one bound to the navigation command — not merely a key that was
        // swallowed somewhere in `on_key`.
        let stroke = alt("up");
        assert_eq!(
            a.keybinds.match_command("session.message.previous", std::slice::from_ref(&stroke)),
            crate::keymap::Match::Full,
            "alt+up must resolve to session.message.previous: {stroke:?}"
        );
        a.on_key(stroke);
        let s = a.selection.clone().expect("alt+up makes a navigation selection");
        assert!(s.dragged, "dragged is what makes the highlight and the copy work");
        assert!(a.selection_from_nav, "alt+up selects as navigation");
        assert!(s.focus.1 >= s.anchor.1 + 2, "a middle row is what used to leak into the rail: {s:?}");
        assert_eq!(s.anchor.0, r.x, "the selection starts at the transcript, not the rail");
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer().clone();
        // No row of the selection paints the rail's columns.
        for y in s.anchor.1..=s.focus.1 {
            for x in 0..r.x {
                assert!(!reversed(&buf, x, y), "({x}, {y}) is left of the transcript at {} and must not be highlighted", r.x);
            }
            assert!(reversed(&buf, r.x, y), "row {y} of the transcript is still highlighted");
        }
        // The rail really holds text inside those rows, so the copy test below is not vacuous.
        let rail = slice(&buf, 0..r.x, s.anchor.1..=s.focus.1);
        assert!(rail.contains("New session") || rail.contains("Long session"), "the fixture must draw text in the rail: {rail:?}");
        // The copy path (the frame the draw stored, as `selection_text` would read it) yields the
        // transcript's columns only — no rail text, and none of the session titles.
        let got = a.selection_text().expect("a nav selection copies");
        assert_eq!(got, slice(&buf, r.x..r.right(), s.anchor.1..=s.focus.1), "the copy is the transcript's columns");
        for rail_text in ["New session", "Long session"] {
            assert!(!got.contains(rail_text), "the copy must not contain rail text {rail_text:?}: {got:?}");
        }
    }

    #[test]
    fn a_nav_selection_copies_only_the_transcript() {
        let (mut a, mut term) = railed();
        let r = a.transcript_rect;
        assert!(r.x > 0, "the fixture needs a left rail: {r:?}");
        assert!(a.navigate_message("session.message.previous"));
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer().clone();
        let s = a.selection.clone().expect("a nav selection");
        assert!(s.focus.1 >= s.anchor.1 + 2, "a middle row is what used to leak: {s:?}");
        let got = s.text(&buf);
        assert_eq!(got, slice(&buf, r.x..r.right(), s.anchor.1..=s.focus.1), "the copy is the transcript's columns");
        // The rail really was inside the old, unbounded span: dropping the bounds puts its text back.
        let unbounded = Selection { bounds: None, ..s.clone() };
        assert_ne!(unbounded.text(&buf), got, "the fixture must draw text in the rail");
    }

    #[test]
    fn a_mouse_drag_selects_the_chat_edge_to_edge_without_the_rail() {
        let (mut a, mut term) = railed();
        let r = a.transcript_rect;
        let rail = a.session_rect.x;
        assert!(rail > 0 && r.y + 2 < 30, "room for three rows with a rail: {r:?}");
        let mid = r.y + 1;
        term.draw(|f| a.draw(f)).unwrap();
        assert!(!reversed(term.backend().buffer(), 0, mid), "nothing is highlighted before the drag");
        // A drag inside the chat still spans its rows edge to edge — that is mouse behaviour and
        // must not change — but the drag now belongs to the chat pane, so the rail columns it
        // used to sweep stay clean. This is the intended post-fix behaviour.
        a.selection_down(r.x + 2, r.y);
        assert!(a.selection_drag(r.x + 2, r.y + 2));
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer();
        for x in 0..rail {
            assert!(!reversed(buf, x, mid), "({x}, {mid}) is the rail and must not be highlighted");
        }
        assert!(reversed(buf, rail, mid), "the chat still selects from its own left edge");
        assert!(reversed(buf, buf.area.right() - 1, mid), "…out to the other edge too");
    }

    /// An app with a terminal pane beside the chat, holding text of its own so a leak into it is
    /// visible. Drawn twice like [`railed`], so both panes' rects and contents are real.
    fn terminalled() -> (App, Terminal<TestBackend>) {
        let mut a = perf_app();
        let sid = long_session(&mut a, 20);
        a.terminal_open = true;
        a.terminal_lists.insert(sid.clone(), vec![serde_json::json!({"id": "pty_1", "title": "Terminal", "sessionID": sid})]);
        a.select_terminal(&sid, Some("pty_1"));
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        a.transcript_complete();
        // Feed the terminal after the first frame: the draw sizes its screen, so the text lands on
        // rows the test can point at.
        if let Some(st) = a.terminal_states.get_mut("pty_1") {
            st.process(b"TERMINAL-ONLY-TEXT\r\nsecond row\r\nthird row\r\n");
        }
        term.draw(|f| a.draw(f)).unwrap();
        (a, term)
    }

    fn mouse(kind: MouseEventKind, x: u16, y: u16) -> MouseEvent {
        MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE }
    }

    /// The rows of the buffer restricted to a per-row column range, joined as [`Selection::text`]
    /// joins them.
    fn slice_rows(buf: &Buffer, rows: std::ops::RangeInclusive<u16>, cols: impl Fn(u16) -> std::ops::Range<u16>) -> String {
        rows.map(|y| slice(buf, cols(y), y..=y)).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_chat_drag_with_a_terminal_open_never_paints_or_copies_the_terminal() {
        let (mut a, mut term) = terminalled();
        let (r, t) = (a.transcript_rect, a.terminal_rect);
        let left = a.session_rect.x;
        assert!(t.x > left && t.width > 0, "the terminal must sit beside the chat: terminal {t:?}, session {:?}", a.session_rect);
        assert!(r.y + 3 < 30, "room for three rows: {r:?}");
        let (y0, y1) = (r.y, r.y + 2);
        // The real mouse path: button down in the chat, drag down two rows, release.
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), 4, y0));
        a.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), 4, y1));
        a.on_mouse(mouse(MouseEventKind::Up(MouseButton::Left), 4, y1));
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer().clone();
        for y in y0..=y1 {
            for x in t.x..t.right() {
                assert!(!reversed(&buf, x, y), "({x}, {y}) is in the terminal pane at {} and must not be highlighted", t.x);
            }
        }
        // The chat itself is still selected edge to edge on the middle row.
        let mid = y0 + 1;
        assert!(reversed(&buf, left, mid), "the chat's own first column is still highlighted");
        assert!(reversed(&buf, t.x - 1, mid), "…up to the terminal's edge");
        let got = a.selection_text().expect("the drag copies");
        // Anchor row starts at the anchor column, the rows between span the chat, the last ends at
        // the focus column — edge to edge inside the chat, never past its right border.
        let expected = slice_rows(&buf, y0..=y1, |y| if y == y0 { 4..t.x } else if y == y1 { left..5 } else { left..t.x });
        assert_eq!(got, expected, "the copy is the chat's columns only");
        // Non-vacuous: the terminal really holds text inside those rows, and an unbounded span
        // (the behaviour before the clamp) picks it up.
        let term_text = slice(&buf, t.x..t.right(), y0..=y1);
        // The pane header takes the first row, so the terminal text starts one row down.
        assert!(term_text.contains("TERMINAL-ONLY-TEXT"), "the fixture must draw text in the terminal: {term_text:?}");
        let unbounded = Selection { bounds: None, ..a.selection.clone().unwrap() };
        assert!(unbounded.text(&buf).contains("TERMINAL-ONLY-TEXT"), "an unbounded drag reaches the terminal, so the clamp is what stops it");
        assert!(!got.contains("second row") && !got.contains("TERMINAL-ONLY-TEXT"), "the copy must not contain terminal text: {got:?}");
    }

    #[test]
    fn a_drag_anchored_in_the_terminal_never_paints_or_copies_the_chat() {
        let (mut a, mut term) = terminalled();
        let (r, t) = (a.transcript_rect, a.terminal_rect);
        assert!(t.x > a.session_rect.x, "the terminal must sit beside the chat: {t:?}");
        let (y0, y1) = (r.y, r.y + 2);
        // The real mouse path: button-down in the terminal focuses it AND
        // starts the selection (pane_mouse used to swallow the down, which
        // made terminal copy impossible).
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), t.x + 2, y0));
        assert!(a.right_focus, "clicking the terminal focuses it");
        a.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), t.x + 2, y1));
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer().clone();
        for y in y0..=y1 {
            for x in 0..t.x {
                assert!(!reversed(&buf, x, y), "({x}, {y}) is left of the terminal at {} and must not be highlighted", t.x);
            }
        }
        let mid = y0 + 1;
        // Bounds are the pane content: the accent margin column and the header
        // row are never painted or copied.
        assert!(!reversed(&buf, t.x, mid), "the accent margin is not selected");
        assert!(reversed(&buf, t.x + 1, mid), "the terminal selects from its content edge");
        let got = a.selection_text().expect("the drag copies");
        let expected = slice_rows(&buf, y0..=y1, |y| {
            if y == y0 {
                t.x + 1..t.x + 1 // header row: outside the content bounds
            } else if y == y1 {
                t.x + 1..t.x + 3
            } else {
                t.x + 1..t.right()
            }
        });
        assert_eq!(got, expected, "the copy is the terminal content only, header excluded");
        assert!(got.contains("TERMINAL-ONLY-TEXT"), "the terminal's own text is copied: {got:?}");
        let unbounded = Selection { bounds: None, ..a.selection.clone().unwrap() };
        assert_ne!(unbounded.text(&buf), got, "an unbounded drag sweeps the chat, so the clamp is what stops it");
    }

    #[test]
    fn a_chat_drag_with_the_rail_never_paints_or_copies_the_rail() {
        let (mut a, mut term) = railed();
        let r = a.transcript_rect;
        let rail = a.session_rect.x;
        assert!(rail > 0 && r.y + 3 < 30, "the fixture needs a left rail and three rows: {r:?}");
        let (y0, y1) = (r.y, r.y + 2);
        let x = r.x + 2;
        a.selection_down(x, y0);
        assert!(a.selection_drag(x, y1));
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer().clone();
        for y in y0..=y1 {
            for c in 0..rail {
                assert!(!reversed(&buf, c, y), "({c}, {y}) is in the rail and must not be highlighted");
            }
        }
        assert!(reversed(&buf, rail, y0 + 1), "the chat still selects from its own left edge");
        let got = a.selection_text().expect("the drag copies");
        let right = a.session_rect.right();
        let expected = slice_rows(&buf, y0..=y1, |y| if y == y0 { x..right } else if y == y1 { rail..x + 1 } else { rail..right });
        assert_eq!(got, expected, "the copy is the chat's columns only");
        // Non-vacuous: the rail really holds text on those rows, and an unbounded drag reaches it.
        let rail_text = slice(&buf, 0..rail, y0..=y1);
        assert!(rail_text.contains("Long session"), "the fixture must draw rail text in those rows: {rail_text:?}");
        let unbounded = Selection { bounds: None, ..a.selection.clone().unwrap() };
        assert!(unbounded.text(&buf).contains("Long session"), "an unbounded drag reaches the rail, so the clamp is what stops it");
        assert!(!got.contains("Long session") && !got.contains("New session"), "the copy must not contain rail text: {got:?}");
    }

    #[test]
    fn a_drag_anchored_in_the_rail_stays_in_the_rail() {
        let (mut a, mut term) = railed();
        let r = a.transcript_rect;
        let rail = a.session_rect.x;
        assert!(rail > 2 && r.y + 3 < 30, "the fixture needs a left rail and three rows: {r:?}");
        let (y0, y1) = (r.y, r.y + 2);
        a.selection_down(2, y0);
        assert!(a.selection_drag(2, y1));
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer().clone();
        for y in y0..=y1 {
            for x in rail..buf.area.right() {
                assert!(!reversed(&buf, x, y), "({x}, {y}) is in the chat and must not be highlighted");
            }
        }
        let mid = y0 + 1;
        assert!(reversed(&buf, 0, mid), "the rail selects from its own first column");
        let got = a.selection_text().expect("the drag copies");
        let expected = slice_rows(&buf, y0..=y1, |y| if y == y0 { 2..rail } else if y == y1 { 0..3 } else { 0..rail });
        assert_eq!(got, expected, "the copy is the rail's columns only");
        let rail_text = slice(&buf, 0..rail, y0..=y1);
        assert!(rail_text.contains("Long session"), "the fixture must draw rail text: {rail_text:?}");
        // Non-vacuous: an unbounded drag of the same span reaches the chat.
        let unbounded = Selection { bounds: None, ..a.selection.clone().unwrap() };
        assert_ne!(unbounded.text(&buf), got, "an unbounded drag sweeps the chat, so the clamp is what stops it");
    }

    #[test]
    fn a_chat_drag_with_the_sidebar_open_never_paints_or_copies_the_sidebar() {
        let mut a = perf_app();
        let _ = long_session(&mut a, 20);
        let mut term = Terminal::new(TestBackend::new(160, 30)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        a.transcript_complete();
        term.draw(|f| a.draw(f)).unwrap();
        let (r, sb) = (a.transcript_rect, a.sidebar_rect);
        assert!(!sb.is_empty() && sb.x > r.right() - 1, "the fixture needs a sidebar right of the chat: sidebar {sb:?}, transcript {r:?}");
        let (y0, y1) = (r.y, r.y + 2);
        a.selection_down(4, y0);
        assert!(a.selection_drag(4, y1));
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer().clone();
        for y in y0..=y1 {
            for x in sb.x..sb.right() {
                assert!(!reversed(&buf, x, y), "({x}, {y}) is in the sidebar at {} and must not be highlighted", sb.x);
            }
        }
        assert!(reversed(&buf, 4, y0 + 1), "the chat still selects across its middle row");
        let got = a.selection_text().expect("the drag copies");
        let expected = slice_rows(&buf, y0..=y1, |y| if y == y0 { 4..sb.x } else if y == y1 { 0..5 } else { 0..sb.x });
        assert_eq!(got, expected, "the copy is the chat's columns only");
        let side = slice(&buf, sb.x..sb.right(), y0..=y1);
        assert!(side.contains("Long session"), "the fixture must draw the session title in the sidebar: {side:?}");
        assert!(!got.contains("Long session"), "the copy must not contain sidebar text: {got:?}");
        let unbounded = Selection { bounds: None, ..a.selection.clone().unwrap() };
        assert_ne!(unbounded.text(&buf), got, "an unbounded drag sweeps the sidebar, so the clamp is what stops it");
    }

    #[test]
    fn a_drag_with_no_session_on_screen_stays_unbounded() {
        let mut a = perf_app();
        assert_eq!(a.route, crate::Route::Home);
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        assert!(a.pane_bounds_at(5, 5).is_none(), "the home route has no pane to clamp to");
        a.selection_down(4, 3);
        assert!(a.selection.clone().unwrap().bounds.is_none());
        assert!(a.selection_drag(4, 5));
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer();
        assert!(reversed(buf, 0, 4), "with no session the drag still spans the row edge to edge");
        assert!(reversed(buf, buf.area.right() - 1, 4), "…out to the other edge");
    }

    #[test]
    fn next_message_selects_it_and_marks_the_selection_as_navigation() {
        let (mut a, _t) = drawn();
        let r = a.transcript_rect;
        assert!(r.height > 0);
        // `session.message.previous` from the bottom moves up to a message above.
        a.on_key(alt("up"));
        let s = a.selection.clone().expect("a nav selection");
        assert!(s.dragged, "dragged is what makes the highlight and the copy work");
        assert_eq!(s.anchor.1, r.y, "the message's first line is the viewport's top row");
        assert!(a.selection_from_nav);
        // `alt+down` (next) selects too.
        a.selection = None;
        a.selection_from_nav = false;
        a.on_key(alt("down"));
        if a.selection.is_some() {
            assert!(a.selection_from_nav);
        }
    }

    #[test]
    fn every_nav_command_selects_the_message_it_lands_on() {
        let (mut a, _t) = drawn();
        for stroke in [alt("up"), alt("down"), alt_shift("up"), alt_shift("down")] {
            a.selection = None;
            a.selection_from_nav = false;
            a.on_key(stroke.clone());
            // `next` at the bottom has nowhere to go; anything that did move selects.
            if a.views.values().any(|v| v.scroll_from_bottom > 0) || a.selection.is_some() {
                assert!(a.selection.is_some(), "{stroke:?} moved without selecting");
                assert!(a.selection_from_nav, "{stroke:?} did not mark the selection");
            }
        }
        a.selection = None;
        a.selection_from_nav = false;
        assert!(a.navigate_message("session.messages_last_user"));
        assert!(a.selection_from_nav, "session.messages_last_user selects too");
    }

    #[test]
    fn the_selection_spans_the_message_and_clamps_to_the_viewport() {
        let (mut a, _t) = drawn();
        let r = a.transcript_rect;
        let top = a.current_top();
        let target = a
            .transcript_marks()
            .iter()
            .rev()
            .find(|(l, _, _)| *l < top)
            .map(|(_, m, _)| m.clone())
            .expect("a message above the viewport");
        let span = a.message_span(&target).expect("a span");
        assert!(a.navigate_message("session.message.previous"));
        let s = a.selection.clone().expect("selection");
        assert_eq!(s.anchor, (r.x, r.y));
        let want = (r.y as usize + span - 1).min(r.bottom().saturating_sub(1) as usize) as u16;
        assert_eq!(s.focus.1, want);
        assert_eq!(s.focus.0, r.right() - 1);
    }

    #[test]
    fn spans_tile_without_gaps_or_overlap() {
        let (mut a, _t) = drawn();
        let marks = a.transcript_marks().to_vec();
        let total = a.tcache.len();
        assert!(marks.len() > 1, "the fixture needs several messages");
        for (i, (line, id, _)) in marks.iter().enumerate() {
            let span = a.message_span(id).expect("every mark has a span");
            let want = match marks.get(i + 1) {
                Some((next, _, _)) => next - line,
                None => total - line,
            };
            assert_eq!(span, want, "{id}");
        }
        // The spans tile the transcript from the first mark's line to its end, so they sum to the
        // whole length minus whatever sits above the first message.
        let sum: usize = marks.iter().map(|(_, id, _)| a.message_span(id).unwrap()).sum();
        assert_eq!(sum, total - marks[0].0);
    }

    #[test]
    fn message_span_works_before_the_transcript_is_complete() {
        let mut a = perf_app();
        let sid = long_session(&mut a, 200);
        // A zero budget with a bounded `need` renders rows from the bottom and then stops, so the
        // top-based marks are not available yet and the bottom-based ones are.
        a.tcache.budget = Some(std::time::Duration::ZERO);
        a.transcript_sync_need(&sid, 100, Some(300));
        assert!(!a.tcache.is_complete(), "the fixture must stay partial");
        let marks = a.tcache.marks_from_bottom();
        assert!(marks.len() > 1, "several messages are rendered: {marks:?}");
        for (i, (d, id, _)) in marks.iter().enumerate() {
            let span = a.message_span(id).expect("a span from the bottom");
            let want = match marks.get(i + 1) {
                Some((older, _, _)) => older - d,
                None => *d,
            };
            assert_eq!(span, want, "{id} in {sid}");
        }
    }

    #[test]
    fn y_copies_a_nav_selection_and_is_consumed() {
        let (mut a, _t) = drawn();
        crate::clipboard::TEST_CLIPBOARD.with(|c| *c.borrow_mut() = None);
        a.navigate_message("session.message.previous");
        assert!(a.selection_from_nav);
        let before = a.editor.text.clone();
        a.on_key(Stroke::key("y"));
        assert!(!a.selection_from_nav, "the flag is cleared by the copy");
        assert!(a.selection.is_none(), "the selection is consumed");
        assert_eq!(a.editor.text, before, "y must not reach the prompt");
        let got = crate::clipboard::TEST_CLIPBOARD.with(|c| c.borrow().clone());
        assert!(got.is_some_and(|t| !t.trim().is_empty()), "nothing was copied");
    }

    #[test]
    fn y_without_a_nav_selection_types_into_the_prompt() {
        let mut a = app();
        let _ = session(&mut a);
        let _ = render_buf(&mut a, 100, 24);
        assert!(a.selection.is_none());
        assert!(!a.selection_from_nav);
        a.on_key(Stroke::key("y"));
        assert_eq!(a.editor.text, "y", "y is ordinary input here");
    }

    #[test]
    fn a_mouse_selection_is_not_a_nav_selection() {
        let (mut a, _t) = drawn();
        a.navigate_message("session.message.previous");
        assert!(a.selection_from_nav);
        a.selection_down(2, 3);
        assert!(!a.selection_from_nav, "a fresh mouse drag is not navigation");
        a.selection_drag(6, 5);
        crate::clipboard::TEST_CLIPBOARD.with(|c| *c.borrow_mut() = None);
        let before = a.editor.text.clone();
        a.on_key(Stroke::key("y"));
        // Not intercepted as a copy: the mouse selection is cleared by the fallthrough and the key
        // types, which is the behaviour mouse selections had before navigation existed.
        let got = crate::clipboard::TEST_CLIPBOARD.with(|c| c.borrow().clone());
        assert!(got.is_none(), "y must not copy a mouse selection");
        assert_eq!(a.editor.text, format!("{before}y"));
        assert!(a.selection.is_none());
        assert!(!a.selection_from_nav);
    }

    #[test]
    fn another_key_clears_the_nav_selection_and_restores_typing() {
        let (mut a, _t) = drawn();
        a.navigate_message("session.message.previous");
        assert!(a.selection.is_some());
        a.on_key(Stroke::key("z"));
        assert!(a.selection.is_none());
        assert!(!a.selection_from_nav);
        // The same key now types.
        a.on_key(Stroke::key("z"));
        assert_eq!(a.editor.text, "zz");
    }
}
