//! Mouse text selection and copy (`src/util/selection.ts`, spec §5.15): drag to select over the
//! rendered screen, copy-on-select (`terminal.copy = "select"`) or right-click copy (`"manual"`).

use super::App;
use crate::keymap::Stroke;
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (u16, u16),
    pub focus: (u16, u16),
    /// The pointer moved since the button went down (not a fresh cell selection).
    pub dragged: bool,
    /// The left button is still down.
    pub active: bool,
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
        let ((x0, y0), (x1, y1)) = self.range();
        if y < y0 || y > y1 {
            return false;
        }
        let from = if y == y0 { x0 } else { 0 };
        let to = if y == y1 { x1 } else { u16::MAX };
        x >= from && x <= to
    }

    /// Selected text from a rendered buffer: rows joined with `\n`, trailing blanks trimmed.
    pub fn text(&self, buf: &Buffer) -> String {
        let area = buf.area;
        let ((x0, y0), (x1, y1)) = self.range();
        let mut rows = Vec::new();
        for y in y0..=y1.min(area.bottom().saturating_sub(1)) {
            let from = if y == y0 { x0 } else { area.x };
            let to = if y == y1 { x1 } else { area.right().saturating_sub(1) };
            let mut line = String::new();
            let mut x = from;
            while x <= to && x < area.right() {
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
        self.selection = Some(Selection { anchor: (x, y), focus: (x, y), dragged: false, active: true });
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
