//! Embedded terminal pane over the persistent PTY WebSocket protocol
//! (`src/component/terminal-pane.tsx`, `src/context/session-terminals.tsx`, spec 06 §9.2).

use super::{App, Toast};
use crate::keymap::{Match, Stroke};
use crate::theme::{Rgba, Theme, color::rgb_to_oklch};
use crate::ui::text::*;
use futures::{SinkExt, StreamExt};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio_tungstenite::tungstenite::Message as WsMessage;

/// `interactionFrame`: `[type:u8][cols:u16 BE][rows:u16 BE][payload…]`.
pub fn interaction_frame(cols: u16, rows: u16, data: Option<&[u8]>) -> Vec<u8> {
    let mut f = Vec::with_capacity(5 + data.map(|d| d.len()).unwrap_or(0));
    f.push(if data.is_some() { 1 } else { 0 });
    f.extend_from_slice(&cols.to_be_bytes());
    f.extend_from_slice(&rows.to_be_bytes());
    if let Some(d) = data {
        f.extend_from_slice(d);
    }
    f
}

/// State of one attached terminal.
pub struct TermState {
    pub id: String,
    pub parser: vt100::Parser,
    pub failure: Option<String>,
    pub tx: Option<UnboundedSender<Vec<u8>>>,
    pub size: (u16, u16),
    pub attached: bool,
    pub controller: bool,
    pub restored: bool,
    pub exited: bool,
    pub pending: Vec<Vec<u8>>,
}

/// Scrollback lines kept by the embedded terminal's parser.
const SCROLLBACK: usize = 1000;

thread_local! {
    /// Set while a guarded vt100 call runs: its panic is expected and handled, so not printed.
    static QUIET_PANIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` catching a panic, without the default hook printing it over the screen.
fn quiet_unwind(f: impl FnOnce()) -> bool {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET_PANIC.with(|q| q.get()) {
                previous(info);
            }
        }));
    });
    QUIET_PANIC.with(|q| q.set(true));
    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_ok();
    QUIET_PANIC.with(|q| q.set(false));
    ok
}

/// vt100 0.15 panics on some ordinary terminal output (insert mode with wide characters, inverted
/// scroll regions, line insertion and deletion near the bottom, ...). Its parser runs on the UI
/// thread, where a panic would end the whole TUI, so a panicking call resets the screen instead.
fn guarded(parser: &mut vt100::Parser, size: (u16, u16), f: impl FnOnce(&mut vt100::Parser)) {
    if !quiet_unwind(|| f(parser)) {
        tracing::warn!("terminal emulator panicked; screen reset");
        *parser = vt100::Parser::new(size.0.max(1), size.1.max(1), SCROLLBACK);
    }
}

impl TermState {
    /// Feed PTY output to the screen.
    pub fn process(&mut self, data: &[u8]) {
        let size = self.parser.screen().size();
        guarded(&mut self.parser, size, |p| p.process(data));
    }

    /// Resize the screen (`rows`, `cols`; zero is treated as one).
    pub fn set_size(&mut self, rows: u16, cols: u16) {
        let size = (rows.max(1), cols.max(1));
        guarded(&mut self.parser, size, |p| p.set_size(size.0, size.1));
    }

    pub(crate) fn new(id: &str) -> TermState {
        TermState {
            id: id.to_string(),
            parser: vt100::Parser::new(24, 80, SCROLLBACK),
            failure: None,
            tx: None,
            size: (80, 24),
            attached: false,
            controller: false,
            restored: false,
            exited: false,
            pending: Vec::new(),
        }
    }

    fn send(&self, frame: Vec<u8>) {
        if self.attached
            && let Some(tx) = &self.tx
        {
            let _ = tx.send(frame);
        }
    }

    pub fn interact(&mut self) {
        if self.restored {
            self.send(interaction_frame(self.size.0, self.size.1, None));
        }
    }

    /// Scroll the pane's scrollback view (positive = older lines). Typing
    /// snaps back to the live screen, tmux-style.
    pub fn scroll_by(&mut self, delta: i32) {
        let cur = self.parser.screen().scrollback() as i32;
        let next = (cur + delta).max(0) as usize;
        self.parser.set_scrollback(next);
    }

    pub fn input(&mut self, data: &[u8]) {
        self.parser.set_scrollback(0);
        if !self.restored {
            self.pending.push(data.to_vec());
            return;
        }
        self.send(interaction_frame(self.size.0, self.size.1, Some(data)));
    }
}

// ---- split layout (the TUI multiplexer) -------------------------------------------------------
//
// One recursive tree per session, docked right of the chat. A leaf is a PTY id, or a
// `pending:<n>` placeholder while its PTY is being created asynchronously: the placeholder is
// visible immediately, focus moves to it when the PTY arrives, and a failure removes it and
// restores the previous focus. The focused leaf is the session's selected terminal, so typing,
// paste and copy always land in exactly one pane. Closing a pane only removes its leaf — the
// PTY keeps running and the picker (`<leader>shift+t`) can reopen it; nothing is killed.

/// Prefix of a placeholder leaf whose PTY has not arrived yet.
pub const PENDING_PREFIX: &str = "pending:";

pub fn is_pending(id: &str) -> bool {
    id.starts_with(PENDING_PREFIX)
}

/// How a split divides its parent: `Side` puts the new pane beside the old one (a vertical
/// divider), `Stack` puts it below (a horizontal divider).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDir {
    Side,
    Stack,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermNode {
    Leaf(String),
    Split { dir: SplitDir, first: Box<TermNode>, second: Box<TermNode> },
}

impl TermNode {
    pub fn leaves(&self, out: &mut Vec<String>) {
        match self {
            TermNode::Leaf(id) => out.push(id.clone()),
            TermNode::Split { first, second, .. } => {
                first.leaves(out);
                second.leaves(out);
            }
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        match self {
            TermNode::Leaf(x) => x == id,
            TermNode::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    /// Rename a leaf in place (a placeholder becoming its PTY). False when absent.
    pub fn replace_leaf(&mut self, old: &str, new: &str) -> bool {
        match self {
            TermNode::Leaf(x) if x == old => {
                *x = new.to_string();
                true
            }
            TermNode::Leaf(_) => false,
            TermNode::Split { first, second, .. } => first.replace_leaf(old, new) || second.replace_leaf(old, new),
        }
    }

    /// Split the `target` leaf: it stays first, `new_id` becomes the second child. Nested and
    /// repeated splits fall out of the recursion. False (tree unchanged) when target is absent.
    pub fn split_leaf(&mut self, target: &str, dir: SplitDir, new_id: &str) -> bool {
        match self {
            TermNode::Leaf(x) if x == target => {
                let old = std::mem::replace(self, TermNode::Leaf(String::new()));
                *self = TermNode::Split { dir, first: Box::new(old), second: Box::new(TermNode::Leaf(new_id.to_string())) };
                true
            }
            TermNode::Leaf(_) => false,
            TermNode::Split { first, second, .. } => first.split_leaf(target, dir, new_id) || second.split_leaf(target, dir, new_id),
        }
    }

    /// Remove a leaf, collapsing its parent split into the sibling. `None` when the tree empties.
    pub fn remove_leaf(self, id: &str) -> Option<TermNode> {
        match self {
            TermNode::Leaf(x) => (x != id).then_some(TermNode::Leaf(x)),
            TermNode::Split { dir, first, second } => match (first.remove_leaf(id), second.remove_leaf(id)) {
                (Some(f), Some(s)) => Some(TermNode::Split { dir, first: Box::new(f), second: Box::new(s) }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            TermNode::Leaf(id) => serde_json::json!({ "leaf": id }),
            TermNode::Split { dir, first, second } => serde_json::json!({
                "split": if *dir == SplitDir::Side { "side" } else { "stack" },
                "first": first.to_json(),
                "second": second.to_json(),
            }),
        }
    }

    /// Parse a persisted tree, dropping leaves `valid` rejects (stale PTY ids, placeholders)
    /// and collapsing splits they empty. Depth-capped so a corrupt store cannot blow the stack.
    pub fn from_json(v: &Value, valid: &dyn Fn(&str) -> bool, depth: usize) -> Option<TermNode> {
        if depth > 16 {
            return None;
        }
        if let Some(id) = v.get("leaf").and_then(|x| x.as_str()) {
            return valid(id).then(|| TermNode::Leaf(id.to_string()));
        }
        let dir = match v.get("split").and_then(|x| x.as_str()) {
            Some("side") => SplitDir::Side,
            Some("stack") => SplitDir::Stack,
            _ => return None,
        };
        let first = v.get("first").and_then(|f| TermNode::from_json(f, valid, depth + 1));
        let second = v.get("second").and_then(|s| TermNode::from_json(s, valid, depth + 1));
        match (first, second) {
            (Some(f), Some(s)) => Some(TermNode::Split { dir, first: Box::new(f), second: Box::new(s) }),
            (Some(only), None) | (None, Some(only)) => Some(only),
            (None, None) => None,
        }
    }
}

/// A session's terminal layout: the split tree plus which leaf has the keyboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TermLayout {
    pub root: Option<TermNode>,
    pub focused: Option<String>,
}

impl TermLayout {
    pub fn leaves(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.leaves(&mut out);
        }
        out
    }

    /// The focused leaf, repaired to the first leaf when the stored focus is gone.
    pub fn focused_leaf(&self) -> Option<String> {
        let leaves = self.leaves();
        match &self.focused {
            Some(f) if leaves.contains(f) => Some(f.clone()),
            _ => leaves.into_iter().next(),
        }
    }
}

/// Divide `area` between the tree's leaves. A one-cell divider sits between split children
/// when there is room for it; tiny areas degrade to one-cell panes rather than overlapping
/// or panicking, and a zero-size area yields zero-size rects.
pub fn layout_rects(node: &TermNode, area: Rect, out: &mut Vec<(String, Rect)>) {
    match node {
        TermNode::Leaf(id) => out.push((id.clone(), area)),
        TermNode::Split { dir, first, second } => {
            let (a, b) = match dir {
                SplitDir::Side => {
                    let divider = u16::from(area.width >= 5);
                    let w = area.width.saturating_sub(divider);
                    let first_w = (w / 2).max(u16::from(w > 0)).min(w);
                    (
                        Rect::new(area.x, area.y, first_w, area.height),
                        Rect::new(area.x + first_w + divider, area.y, w - first_w, area.height),
                    )
                }
                SplitDir::Stack => {
                    let divider = u16::from(area.height >= 5);
                    let h = area.height.saturating_sub(divider);
                    let first_h = (h / 2).max(u16::from(h > 0)).min(h);
                    (
                        Rect::new(area.x, area.y, area.width, first_h),
                        Rect::new(area.x, area.y + first_h + divider, area.width, h - first_h),
                    )
                }
            };
            layout_rects(first, a, out);
            layout_rects(second, b, out);
        }
    }
}

/// A pane's content rect: below the header row, right of the accent margin.
/// Copy/selection bounds use this, so a drag or copy mode never copies the
/// header (`● 1/3 bash · …`) or the focus bar.
pub fn pane_content_rect(rect: Rect) -> Rect {
    Rect::new(
        rect.x.saturating_add(1).min(rect.right()),
        rect.y.saturating_add(1).min(rect.bottom()),
        rect.width.saturating_sub(1),
        rect.height.saturating_sub(1),
    )
}

/// A pane's header, responsive to its width: the short id is dropped first, then
/// the hint shortens, so a split pane never shows a hint cut mid-phrase
/// (`leader d split ·] pane`). The marker + position + title always survive.
pub fn pane_header(index: usize, count: usize, title: &str, short: &str, is_focused: bool, right_focus: bool, width: u16) -> String {
    let avail = width.saturating_sub(1) as usize; // left margin column
    let fits = |s: &str| s.chars().count() <= avail;
    // A placeholder has no meaningful short id (`pending:1` -> `ding:1`): omit it.
    let short = if short.is_empty() { None } else { Some(short) };
    if is_focused && right_focus {
        for candidate in [
            match short {
                Some(short) => format!("● {index}/{count} {title} · {short}  leader d split · ] pane · ← chat"),
                None => format!("● {index}/{count} {title}  leader d split · ] pane · ← chat"),
            },
            format!("● {index}/{count} {title} · leader d split · ] pane"),
            format!("● {index}/{count} {title} · leader d split"),
            format!("● {index}/{count} {title}"),
        ] {
            if fits(&candidate) {
                return candidate;
            }
        }
        format!("● {index}/{count} {title}")
    } else if is_focused {
        for candidate in [
            match short {
                Some(short) => format!("● {index}/{count} {title} · {short}  leader → terminal"),
                None => format!("● {index}/{count} {title}  leader → terminal"),
            },
            format!("● {index}/{count} {title} · leader → terminal"),
            format!("● {index}/{count} {title}"),
        ] {
            if fits(&candidate) {
                return candidate;
            }
        }
        format!("● {index}/{count} {title}")
    } else {
        let full = match short {
            Some(short) => format!("○ {index}/{count} {title} · {short}"),
            None => format!("○ {index}/{count} {title}"),
        };
        if fits(&full) {
            full
        } else {
            format!("○ {index}/{count} {title}")
        }
    }
}

/// The payload a paste of `text` sends into the pane. `bracketed_paste` is the program's own
/// request (`\x1b[?2004h`, tracked by the vt100 parser): it must get the markers, and a program that
/// never asked must not see them, so the wrappers are added only when it did ask. The text is
/// otherwise byte-faithful — no path-to-chip handling, no newline collapsing.
pub fn paste_payload(text: &str, bracketed_paste: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 12);
    if bracketed_paste {
        out.extend_from_slice(b"\x1b[200~");
    }
    out.extend_from_slice(text.as_bytes());
    if bracketed_paste {
        out.extend_from_slice(b"\x1b[201~");
    }
    out
}

/// Encode a key stroke as terminal input bytes (xterm).
pub fn encode_key(s: &Stroke) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if s.meta {
        out.push(0x1b);
    }
    let seq: &[u8] = match s.name.as_str() {
        "return" => b"\r",
        "escape" => b"\x1b",
        "tab" if s.shift => b"\x1b[Z",
        "tab" => b"\t",
        "backspace" => b"\x7f",
        "delete" => b"\x1b[3~",
        "insert" => b"\x1b[2~",
        "up" => b"\x1b[A",
        "down" => b"\x1b[B",
        "right" => b"\x1b[C",
        "left" => b"\x1b[D",
        "home" => b"\x1b[H",
        "end" => b"\x1b[F",
        "pageup" => b"\x1b[5~",
        "pagedown" => b"\x1b[6~",
        "space" if s.ctrl => b"\x00",
        "space" => b" ",
        "f1" => b"\x1bOP",
        "f2" => b"\x1bOQ",
        "f3" => b"\x1bOR",
        "f4" => b"\x1bOS",
        name => {
            let mut chars = name.chars();
            let c = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if s.ctrl {
                let lc = c.to_ascii_lowercase();
                if lc.is_ascii_lowercase() {
                    out.push(lc as u8 - b'a' + 1);
                    return Some(out);
                }
                match c {
                    '[' => out.push(0x1b),
                    '\\' => out.push(0x1c),
                    ']' => out.push(0x1d),
                    '^' => out.push(0x1e),
                    '_' | '-' => out.push(0x1f),
                    _ => return None,
                }
                return Some(out);
            }
            let c = if s.shift { c.to_ascii_uppercase() } else { c };
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            return Some(out);
        }
    };
    out.extend_from_slice(seq);
    Some(out)
}

fn hue_distance(a: f64, b: f64) -> f64 {
    let d = (a - b).abs();
    d.min(360.0 - d)
}

fn terminal_hue(t: &Theme, target: f64) -> Rgba {
    let mut best: Option<(f64, Rgba)> = None;
    for (_, scale) in &t.hues {
        let c = scale[1];
        if c.a == 0 {
            continue;
        }
        let o = rgb_to_oklch(c.r as f64 / 255.0, c.g as f64 / 255.0, c.b as f64 / 255.0);
        if o.c < 0.03 {
            continue;
        }
        let d = hue_distance(o.h, target);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, c));
        }
    }
    match best {
        Some((d, c)) if d <= 30.0 => c,
        _ => t.accent(200),
    }
}

/// `terminalPalette`: the 16 ANSI colors derived from the theme.
pub fn terminal_palette(t: &Theme, dark: bool) -> [Rgba; 16] {
    let black = t.hue("neutral", if dark { 800 } else { 200 });
    let white = t.hue("neutral", if dark { 200 } else { 800 });
    let bright_white = t.hue("neutral", if dark { 100 } else { 900 });
    let blue = terminal_hue(t, rgb_to_oklch(0.0, 0.0, 1.0).h);
    let magenta = terminal_hue(t, rgb_to_oklch(1.0, 0.0, 1.0).h);
    let normal = [t.text.feedback.error.base, t.text.feedback.success.base, t.text.feedback.warning.base, blue, magenta, t.text.feedback.info.base, white];
    let mut out = [Rgba::default(); 16];
    out[0] = black;
    out[1..8].copy_from_slice(&normal);
    out[8] = t.text.muted;
    for i in 0..6 {
        out[9 + i] = t.dec(normal[i]);
    }
    out[15] = bright_white;
    out
}

fn map_color(c: vt100::Color, palette: &[Rgba; 16], default: Rgba) -> Color {
    match c {
        // A fully transparent default (`background.raised.base` with alpha 0) leaves the terminal's own
        // background showing (`transparentBackground`).
        vt100::Color::Default => default.tui_or_reset(),
        vt100::Color::Idx(i) if i < 16 => palette[i as usize].tui(),
        vt100::Color::Idx(i) => crate::theme::color::ansi(i as i64).tui(),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

/// Render a vt100 screen into `area`.
pub fn render_screen(buf: &mut Buffer, area: Rect, screen: &vt100::Screen, t: &Theme, dark: bool, show_cursor: bool) -> Option<(u16, u16)> {
    let palette = terminal_palette(t, dark);
    let bg_default = t.background.raised.base;
    let (rows, cols) = screen.size();
    for r in 0..rows.min(area.height) {
        for c in 0..cols.min(area.width) {
            let Some(cell) = screen.cell(r, c) else { continue };
            if cell.is_wide_continuation() {
                continue;
            }
            let mut fgc = map_color(cell.fgcolor(), &palette, t.text.base);
            let mut bgc = map_color(cell.bgcolor(), &palette, bg_default);
            if cell.inverse() {
                std::mem::swap(&mut fgc, &mut bgc);
            }
            let mut st = Style::default().fg(fgc).bg(bgc);
            if cell.bold() {
                st = st.add_modifier(Modifier::BOLD);
            }
            if cell.italic() {
                st = st.add_modifier(Modifier::ITALIC);
            }
            if cell.underline() {
                st = st.add_modifier(Modifier::UNDERLINED);
            }
            let text = cell.contents();
            let text = if text.is_empty() { " ".to_string() } else { text };
            put(buf, area.x + c, area.y + r, &text, st, (area.width - c) as usize);
        }
    }
    if show_cursor && !screen.hide_cursor() {
        let (r, c) = screen.cursor_position();
        if r < area.height && c < area.width {
            return Some((area.x + c, area.y + r));
        }
    }
    None
}

impl App {
    /// Terminals of a session and the selected one. The selected terminal is the focused
    /// pane of the session's split layout when one is materialized; the keyed store is the
    /// persisted copy of that same fact (and the only copy before a layout exists).
    pub fn session_terminals(&self, sid: &str) -> (Vec<Value>, Option<String>) {
        let list = self.terminal_lists.get(sid).cloned().unwrap_or_default();
        let known = |id: &str| list.is_empty() || list.iter().any(|t| t.get("id").and_then(|x| x.as_str()) == Some(id));
        if let Some(layout) = self.terminal_layouts.get(sid)
            && let Some(focused) = layout.focused_leaf()
            && !is_pending(&focused)
            && known(&focused)
        {
            return (list, Some(focused));
        }
        let selected = self
            .keyed
            .get("session-terminal-selection")
            .and_then(|v| v.pointer(&format!("/sessions/{sid}")).and_then(|s| s.as_str()).map(|s| s.to_string()))
            .filter(|id| list.iter().any(|t| t.get("id").and_then(|x| x.as_str()) == Some(id.as_str())));
        (list, selected)
    }

    pub fn refresh_terminals(&mut self, sid: &str) {
        let c = self.client.clone();
        let s = sid.to_string();
        self.spawn(async move { c.terminals(&s).await.map(|l| (s, l)) }, |app, r| {
            if let Ok((sid, list)) = r {
                app.terminal_lists.insert(sid.clone(), list);
                // The fresh list is authoritative: panes whose PTY is gone (deleted by
                // another client) leave the layout instead of showing a dead pane forever.
                app.prune_terminal_layout(&sid);
                app.dirty = true;
            }
        });
    }

    /// Drop layout leaves the session's terminal list no longer knows (placeholders stay:
    /// their PTY is still being created). No-op until a list has actually been fetched.
    pub fn prune_terminal_layout(&mut self, sid: &str) {
        let Some(list) = self.terminal_lists.get(sid) else { return };
        let ids: Vec<String> = list.iter().filter_map(|t| t.get("id").and_then(|x| x.as_str()).map(|x| x.to_string())).collect();
        let Some(layout) = self.terminal_layouts.get(sid).cloned() else { return };
        let mut root = layout.root.clone();
        for leaf in layout.leaves() {
            if !is_pending(&leaf) && !ids.contains(&leaf) {
                root = root.and_then(|r| r.remove_leaf(&leaf));
            }
        }
        if root == layout.root {
            return;
        }
        let focused = layout.focused.filter(|f| root.as_ref().is_some_and(|r| r.contains(f)));
        self.terminal_layouts.insert(sid.to_string(), TermLayout { root, focused });
        self.selection = None;
        if self.session_id() == Some(sid) && !self.terminal_dock_visible() {
            self.right_focus = false;
        }
        self.persist_terminal_layout(sid);
        self.sync_terminal_selection(sid);
    }

    /// Materialize a session's layout: the in-memory tree, else the persisted tree
    /// (validated against the known terminal list), else a single pane for the selected
    /// terminal. Session switches restore each session's own layout and focus this way.
    pub fn ensure_terminal_layout(&mut self, sid: &str) {
        if self.terminal_layouts.contains_key(sid) {
            return;
        }
        let (list, selected) = self.session_terminals(sid);
        let ids: Vec<String> = list.iter().filter_map(|t| t.get("id").and_then(|x| x.as_str()).map(|x| x.to_string())).collect();
        let stored = self.keyed.get("terminal-layout").and_then(|v| v.pointer(&format!("/sessions/{sid}")).cloned());
        let mut layout = TermLayout::default();
        if let Some(stored) = stored {
            // With no list fetched yet every persisted id is provisionally valid; the
            // refresh that follows prunes the stale ones.
            let valid = |id: &str| !is_pending(id) && (ids.is_empty() || ids.iter().any(|x| x == id));
            layout.root = stored.get("root").and_then(|r| TermNode::from_json(r, &valid, 0));
            layout.focused = stored.get("focused").and_then(|f| f.as_str()).map(|f| f.to_string()).filter(|f| layout.root.as_ref().is_some_and(|r| r.contains(f)));
        }
        if layout.root.is_none()
            && let Some(sel) = selected
        {
            layout.focused = Some(sel.clone());
            layout.root = Some(TermNode::Leaf(sel));
        }
        self.terminal_layouts.insert(sid.to_string(), layout);
    }

    /// Persist a session's layout (placeholders are never persisted: a restart must not
    /// resurrect a pane whose creation never finished).
    pub fn persist_terminal_layout(&self, sid: &str) {
        let Some(layout) = self.terminal_layouts.get(sid) else { return };
        if layout.leaves().iter().any(|l| is_pending(l)) {
            return;
        }
        let value = serde_json::json!({
            "root": layout.root.as_ref().map(|r| r.to_json()),
            "focused": layout.focused_leaf(),
        });
        let sid = sid.to_string();
        self.keyed.update("terminal-layout", move |v| {
            if !v.is_object() {
                *v = serde_json::json!({});
            }
            if !v.get("sessions").is_some_and(|s| s.is_object()) {
                v["sessions"] = serde_json::json!({});
            }
            v["sessions"][sid] = value;
        });
    }

    /// Write the focused real pane into the legacy selection store, so other clients and
    /// a layout-less restart agree on which terminal is selected.
    pub fn sync_terminal_selection(&self, sid: &str) {
        let focused = self
            .terminal_layouts
            .get(sid)
            .and_then(|l| l.focused_leaf())
            .filter(|f| !is_pending(f));
        let sid = sid.to_string();
        self.keyed.update("session-terminal-selection", move |v| {
            if !v.is_object() {
                *v = serde_json::json!({});
            }
            if !v.get("sessions").is_some_and(|s| s.is_object()) {
                v["sessions"] = serde_json::json!({});
            }
            v["sessions"][sid] = match focused {
                Some(p) => Value::String(p),
                None => Value::Null,
            };
        });
    }

    /// The current session's focused leaf (PTY id or placeholder), if the dock has panes.
    pub fn focused_terminal_leaf(&self) -> Option<String> {
        let sid = self.session_id()?;
        self.terminal_layouts.get(sid).and_then(|l| l.focused_leaf())
    }

    /// Is the terminal dock actually drawn for the current session (any pane,
    /// placeholder included)? An explicitly opened sidebar or a diff panel takes the
    /// right side instead, so the dock is NOT visible then — typing must never land
    /// in a pane the user cannot see. Distinct from `terminal_visible`, which names
    /// the focused real PTY.
    pub fn terminal_dock_visible(&self) -> bool {
        if self.active_panel().is_some() {
            return false;
        }
        let Some(sid) = self.session_id() else { return false };
        if self.view_of(sid).and_then(|v| v.sidebar_open) == Some(true) {
            return false;
        }
        self.terminal_dock_exists()
    }

    /// The dock is open with panes, whether or not something (sidebar/panel) is
    /// covering it right now. Focus/open commands use this, then clear the cover.
    pub fn terminal_dock_exists(&self) -> bool {
        if !self.terminal_open {
            return false;
        }
        let Some(sid) = self.session_id() else { return false };
        match self.terminal_layouts.get(sid) {
            Some(layout) => !layout.leaves().is_empty(),
            None => self.session_terminals(sid).1.is_some(),
        }
    }

    /// Set a session's dock open/closed, remembered per session in memory and in the
    /// keyed store (a restart restores it). The live flag only flips for the routed
    /// session: a background session's PTY arriving must not open this session's dock.
    pub fn set_terminal_dock_open(&mut self, sid: &str, open: bool) {
        if self.session_id() == Some(sid) {
            self.terminal_open = open;
        }
        self.terminal_open_by_session.insert(sid.to_string(), open);
        let sid = sid.to_string();
        self.keyed.update("terminal-dock-open", move |v| {
            if !v.is_object() {
                *v = serde_json::json!({});
            }
            if !v.get("sessions").is_some_and(|s| s.is_object()) {
                v["sessions"] = serde_json::json!({});
            }
            v["sessions"][sid] = Value::Bool(open);
        });
    }

    /// Bring the dock forward: open it, take the right side back from a panel or an
    /// explicitly opened sidebar (both would otherwise hide the panes).
    pub fn open_terminal_dock(&mut self, sid: &str) {
        if self.active_panel().is_some() {
            self.close_panel();
        }
        if self.view_of(sid).and_then(|v| v.sidebar_open) == Some(true) {
            self.view_mut_of(sid).sidebar_open = None;
        }
        self.set_terminal_dock_open(sid, true);
    }

    /// Focus one pane of a session's layout. Focus is what typing, paste and copy obey,
    /// so any selection from another pane (or the chat) is dropped here.
    pub fn focus_terminal_leaf(&mut self, sid: &str, leaf: &str) -> bool {
        self.ensure_terminal_layout(sid);
        let Some(layout) = self.terminal_layouts.get_mut(sid) else { return false };
        if !layout.leaves().iter().any(|l| l == leaf) {
            return false;
        }
        if layout.focused.as_deref() != Some(leaf) {
            self.selection = None;
        }
        layout.focused = Some(leaf.to_string());
        self.open_terminal_dock(sid);
        self.right_focus = true;
        if !is_pending(leaf) {
            self.attach_terminal(leaf);
            if let Some(st) = self.terminal_states.get_mut(leaf) {
                st.interact();
            }
        }
        self.persist_terminal_layout(sid);
        self.sync_terminal_selection(sid);
        self.dirty = true;
        true
    }

    /// Select a terminal (picker, next/previous, composer): if it already has a pane,
    /// focus that pane and leave the layout alone; otherwise it replaces the focused
    /// pane, so the other splits survive. `None` deselects (legacy close).
    pub fn select_terminal(&mut self, sid: &str, pty: Option<&str>) {
        self.ensure_terminal_layout(sid);
        match pty {
            Some(p) => {
                let leaves = self.terminal_layouts.get(sid).map(|l| l.leaves()).unwrap_or_default();
                if leaves.iter().any(|l| l == p) {
                    self.focus_terminal_leaf(sid, p);
                    return;
                }
                self.selection = None;
                if let Some(layout) = self.terminal_layouts.get_mut(sid) {
                    let focused = layout.focused_leaf();
                    match (&mut layout.root, focused) {
                        (Some(root), Some(focused)) => {
                            root.replace_leaf(&focused, p);
                        }
                        _ => layout.root = Some(TermNode::Leaf(p.to_string())),
                    }
                    layout.focused = Some(p.to_string());
                }
                self.open_terminal_dock(sid);
                self.right_focus = true;
                self.attach_terminal(p);
                self.persist_terminal_layout(sid);
                self.sync_terminal_selection(sid);
            }
            None => {
                self.terminal_layouts.insert(sid.to_string(), TermLayout::default());
                self.selection = None;
                self.right_focus = false;
                self.persist_terminal_layout(sid);
                self.sync_terminal_selection(sid);
            }
        }
        self.dirty = true;
    }

    /// Create a terminal asynchronously. `split` adds a placeholder pane beside/below the
    /// focused one; without it the placeholder replaces the focused pane (the `new
    /// terminal` semantics). With no pane yet either form creates the first one. Focus
    /// moves to the new pane when its PTY arrives — unless the user has since moved to
    /// the chat or another pane, whose keyboard is never stolen. A failure removes the
    /// placeholder and restores the previous pane.
    pub fn create_terminal(&mut self, sid: &str, split: Option<SplitDir>) {
        self.ensure_terminal_layout(sid);
        self.terminal_pending_seq += 1;
        let placeholder = format!("{PENDING_PREFIX}{}", self.terminal_pending_seq);
        let prev_focus = self.terminal_layouts.get(sid).and_then(|l| l.focused_leaf());
        let replaced = if split.is_none() { prev_focus.clone() } else { None };
        self.selection = None;
        if let Some(layout) = self.terminal_layouts.get_mut(sid) {
            match (&mut layout.root, &prev_focus, split) {
                (Some(root), Some(focused), Some(dir)) => {
                    root.split_leaf(focused, dir, &placeholder);
                }
                (Some(root), Some(focused), None) => {
                    root.replace_leaf(focused, &placeholder);
                }
                _ => layout.root = Some(TermNode::Leaf(placeholder.clone())),
            }
            // A split keeps the keyboard on the old pane until the PTY arrives; a first
            // terminal (or a replacement) focuses the placeholder so typing cannot leak
            // into the chat while it loads.
            if split.is_none() || prev_focus.is_none() {
                layout.focused = Some(placeholder.clone());
            }
        }
        self.open_terminal_dock(sid);
        self.right_focus = true;
        self.dirty = true;
        let c = self.client.clone();
        let s = sid.to_string();
        let sid = sid.to_string();
        let cwd = self.store.session(&sid).map(|x| x.location.directory.clone());
        self.spawn(
            async move {
                let t = c.terminal_create(&s, cwd.as_deref()).await?;
                let list = c.terminals(&s).await?;
                Ok((s, t, list))
            },
            move |app, r| match r {
                Ok((sid, t, list)) => {
                    app.terminal_lists.insert(sid.clone(), list);
                    let Some(id) = t.get("id").and_then(|x| x.as_str()).map(|x| x.to_string()) else {
                        app.fail_terminal_placeholder(&sid, &placeholder, prev_focus.as_deref(), replaced.as_deref());
                        return;
                    };
                    if app.terminal_cancelled.remove(&placeholder) {
                        // The user closed the placeholder pane while it loaded. The PTY
                        // keeps running; the picker can reopen it.
                        return;
                    }
                    app.ensure_terminal_layout(&sid);
                    let mut placed = false;
                    if let Some(layout) = app.terminal_layouts.get_mut(&sid)
                        && let Some(root) = &mut layout.root
                    {
                        placed = root.replace_leaf(&placeholder, &id);
                    }
                    if !placed {
                        // The placeholder is gone (layout reset meanwhile): show the new
                        // terminal in the focused pane rather than losing it.
                        app.select_terminal(&sid, Some(&id));
                        return;
                    }
                    let user_moved = app
                        .terminal_layouts
                        .get(&sid)
                        .and_then(|l| l.focused_leaf())
                        .is_some_and(|f| f != placeholder && Some(&f) != prev_focus.as_ref());
                    if !user_moved && let Some(layout) = app.terminal_layouts.get_mut(&sid) {
                        layout.focused = Some(id.clone());
                    }
                    app.attach_terminal(&id);
                    if app.session_id() == Some(sid.as_str()) && app.right_focus {
                        app.selection = None;
                    }
                    app.persist_terminal_layout(&sid);
                    app.sync_terminal_selection(&sid);
                    app.dirty = true;
                }
                Err(_) => app.fail_terminal_placeholder(&sid, &placeholder, prev_focus.as_deref(), replaced.as_deref()),
            },
        );
    }

    /// A placeholder's PTY never arrived: remove it (restoring a replaced pane), put the
    /// focus back where it was, and say so.
    fn fail_terminal_placeholder(&mut self, sid: &str, placeholder: &str, prev_focus: Option<&str>, replaced: Option<&str>) {
        if self.terminal_cancelled.remove(placeholder) {
            return;
        }
        self.ensure_terminal_layout(sid);
        if let Some(layout) = self.terminal_layouts.get_mut(sid) {
            if let Some(old) = replaced {
                if let Some(root) = &mut layout.root {
                    root.replace_leaf(placeholder, old);
                }
            } else if let Some(root) = layout.root.take() {
                layout.root = root.remove_leaf(placeholder);
            }
            let leaves = layout.leaves();
            if layout.focused.as_deref() == Some(placeholder) || layout.focused.as_ref().is_none_or(|f| !leaves.contains(f)) {
                layout.focused = prev_focus.filter(|f| leaves.iter().any(|l| l == f)).map(|f| f.to_string()).or_else(|| leaves.into_iter().next());
            }
        }
        // A failure in a session the user has since left must not toast over, or
        // clear the selection of, the session now on screen.
        if self.session_id() == Some(sid) {
            if !self.terminal_dock_visible() {
                self.right_focus = false;
            }
            self.selection = None;
            self.toast(Toast::new("error", "Unable to load terminal"));
        }
        self.persist_terminal_layout(sid);
        self.sync_terminal_selection(sid);
        self.dirty = true;
    }

    pub fn new_terminal(&mut self, sid: &str) {
        self.create_terminal(sid, None);
    }

    /// Split the focused pane with a new terminal (side by side or stacked).
    pub fn split_terminal(&mut self, sid: &str, dir: SplitDir) {
        // Minimum pane size, judged on the RESULTING panes: each side of the new
        // split (minus the one-cell divider) must stay usable — at least 16 columns
        // side by side, at least 6 rows stacked. Geometry comes from the last drawn
        // frame, or the tree laid over the dock before the first draw, so the guard
        // cannot be bypassed by splitting before a frame exists.
        self.ensure_terminal_layout(sid);
        if let Some(focused) = self.terminal_layouts.get(sid).and_then(|l| l.focused_leaf())
            && let Some((_, rect)) = self.terminal_pane_geometry(sid).into_iter().find(|(id, _)| *id == focused)
        {
            let resulting = match dir {
                SplitDir::Side => (rect.width.saturating_sub(1)) / 2,
                SplitDir::Stack => (rect.height.saturating_sub(1)) / 2,
            };
            let minimum = match dir {
                SplitDir::Side => 16,
                SplitDir::Stack => 6,
            };
            if resulting < minimum {
                self.toast(Toast::new("warning", "Pane too small to split"));
                return;
            }
        }
        self.create_terminal(sid, Some(dir));
    }

    /// Close the focused pane: its leaf leaves the layout and focus moves to a neighbour.
    /// The PTY itself keeps running (unlike the GUI, which kills it after a confirm) —
    /// reopen it from the terminal picker. Closing the last pane closes the dock.
    pub fn close_terminal_pane(&mut self, sid: &str) -> bool {
        self.ensure_terminal_layout(sid);
        let Some(focused) = self.terminal_layouts.get(sid).and_then(|l| l.focused_leaf()) else {
            return false;
        };
        let leaves = self.terminal_layouts.get(sid).map(|l| l.leaves()).unwrap_or_default();
        let at = leaves.iter().position(|l| *l == focused).unwrap_or(0);
        if is_pending(&focused) {
            self.terminal_cancelled.insert(focused.clone());
        }
        self.selection = None;
        if let Some(layout) = self.terminal_layouts.get_mut(sid) {
            if let Some(root) = layout.root.take() {
                layout.root = root.remove_leaf(&focused);
            }
            let rest = layout.leaves();
            layout.focused = rest.get(at.min(rest.len().saturating_sub(1))).cloned().or_else(|| rest.into_iter().next());
        }
        let rest = self.terminal_layouts.get(sid).map(|l| l.leaves()).unwrap_or_default();
        if rest.is_empty() {
            self.set_terminal_dock_open(sid, false);
            self.right_focus = false;
        } else if let Some(next) = self.terminal_layouts.get(sid).and_then(|l| l.focused_leaf()) {
            // Focus the neighbour without reopening a dock the user had hidden.
            let was_open = self.terminal_open;
            self.focus_terminal_leaf(sid, &next);
            self.set_terminal_dock_open(sid, was_open);
            if !was_open {
                self.right_focus = false;
            }
        }
        self.persist_terminal_layout(sid);
        self.sync_terminal_selection(sid);
        self.dirty = true;
        true
    }

    /// Cycle pane focus (wrapping). With a single pane this is the caller's cue to walk
    /// the session's terminal list instead.
    pub fn cycle_terminal_pane(&mut self, sid: &str, delta: isize) -> bool {
        self.ensure_terminal_layout(sid);
        // Placeholders are panes too: cycling must be able to land on one (typing
        // swallowed, leader shift+w cancels it), never skip past it.
        let leaves: Vec<String> = self.terminal_layouts.get(sid).map(|l| l.leaves()).unwrap_or_default();
        if leaves.len() < 2 {
            return false;
        }
        let focused = self.terminal_layouts.get(sid).and_then(|l| l.focused_leaf());
        let at = focused.as_ref().and_then(|f| leaves.iter().position(|l| l == f)).unwrap_or(0);
        let next = (at as isize + delta).rem_euclid(leaves.len() as isize) as usize;
        let target = leaves[next].clone();
        self.focus_terminal_leaf(sid, &target)
    }

    /// Move pane focus in a direction (`-1/0/1` each axis), by drawn geometry. From the
    /// chat any direction enters the dock; moving left past the leftmost pane returns to
    /// the chat. Other edges keep the focus where it is.
    pub fn focus_terminal_direction(&mut self, sid: &str, dx: isize, dy: isize) -> bool {
        self.ensure_terminal_layout(sid);
        let Some(focused) = self.terminal_layouts.get(sid).and_then(|l| l.focused_leaf()) else {
            return false;
        };
        if !self.right_focus {
            return self.focus_terminal_leaf(sid, &focused);
        }
        let rects = self.terminal_pane_geometry(sid);
        let Some((_, cur)) = rects.iter().find(|(id, _)| *id == focused) else {
            return false;
        };
        let cur = *cur;
        let center = |r: &Rect| (r.x as isize + r.width as isize / 2, r.y as isize + r.height as isize / 2);
        let (cx, cy) = center(&cur);
        let mut best: Option<(isize, String)> = None;
        for (id, r) in &rects {
            if *id == focused {
                continue;
            }
            let (x, y) = center(r);
            let (ddx, ddy) = (x - cx, y - cy);
            if (dx != 0 && ddx.signum() != dx) || (dy != 0 && ddy.signum() != dy) {
                continue;
            }
            // A pane that overlaps on the perpendicular axis is the one visually in
            // that direction (down from the top-right pane is the bottom-right pane,
            // not the tall left pane whose centre happens to be nearer). Only when
            // nothing overlaps does centre distance decide.
            let overlaps = if dx != 0 {
                r.y < cur.bottom() && cur.y < r.bottom()
            } else {
                r.x < cur.right() && cur.x < r.right()
            };
            let score = (if overlaps { 0 } else { 100_000 })
                + if dx != 0 { ddx.abs() * 4 + ddy.abs() } else { ddy.abs() * 4 + ddx.abs() };
            if best.as_ref().is_none_or(|(s, _)| score < *s) {
                best = Some((score, id.clone()));
            }
        }
        match best {
            Some((_, target)) => self.focus_terminal_leaf(sid, &target),
            None if dx < 0 => {
                self.selection = None;
                self.right_focus = false;
                self.dirty = true;
                true
            }
            None => false,
        }
    }

    /// Pane rectangles for geometry decisions: the last drawn frame's when they match the
    /// layout, else the tree laid out over the dock (or a nominal area before first draw).
    pub fn terminal_pane_geometry(&self, sid: &str) -> Vec<(String, Rect)> {
        let leaves = self.terminal_layouts.get(sid).map(|l| l.leaves()).unwrap_or_default();
        if self.session_id() == Some(sid)
            && self.terminal_pane_rects.len() == leaves.len()
            && self.terminal_pane_rects.iter().all(|(id, _)| leaves.contains(id))
        {
            return self.terminal_pane_rects.clone();
        }
        let area = if self.terminal_rect.is_empty() { Rect::new(0, 0, 100, 40) } else { self.terminal_rect };
        let mut out = Vec::new();
        if let Some(root) = self.terminal_layouts.get(sid).and_then(|l| l.root.as_ref()) {
            layout_rects(root, area, &mut out);
        }
        out
    }

    /// The focused pane's drawn rectangle (copy bounds, selection ownership).
    pub fn focused_pane_rect(&self) -> Option<Rect> {
        let focused = self.focused_terminal_leaf()?;
        self.terminal_pane_rects.iter().find(|(id, _)| *id == focused).map(|(_, r)| *r)
    }

    /// Start (once) the WebSocket attachment for a PTY.
    pub fn attach_terminal(&mut self, pty: &str) {
        if self.terminal_states.contains_key(pty) {
            return;
        }
        self.terminal_states.insert(pty.to_string(), TermState::new(pty));
        let Ok(handle) = tokio::runtime::Handle::try_current() else { return };
        let c = self.client.clone();
        let tx = self.tx.clone();
        let id = pty.to_string();
        let attachment = crate::util::id_body(false);
        let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        if let Some(st) = self.terminal_states.get_mut(pty) {
            st.tx = Some(in_tx);
        }
        let apply = move |id: String, f: Box<dyn FnOnce(&mut TermState) + Send>| {
            let _ = tx.send(super::AppMsg::Apply(Box::new(move |app: &mut App| {
                if let Some(st) = app.terminal_states.get_mut(&id) {
                    f(st);
                }
                app.dirty = true;
            })));
        };
        handle.spawn(async move {
            let fail = |m: &str| {
                let m = m.to_string();
                apply(id.clone(), Box::new(move |st| st.failure = Some(m)));
            };
            let snapshot = match c.terminal_snapshot(&id).await {
                Ok(s) => s,
                Err(_) => return fail("Terminal connection failed"),
            };
            let cols = snapshot.pointer("/info/size/cols").and_then(|v| v.as_u64()).unwrap_or(80) as u16;
            let rows = snapshot.pointer("/info/size/rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
            let tail = snapshot.pointer("/info/output/tail").and_then(|v| v.as_i64()).unwrap_or(0);
            use base64::Engine;
            let checkpoint = snapshot.get("checkpoint").and_then(|v| v.as_str()).and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok()).unwrap_or_default();
            apply(
                id.clone(),
                Box::new(move |st| {
                    st.set_size(rows, cols);
                    st.process(&checkpoint);
                }),
            );
            let ticket = match c.terminal_ticket(&id).await {
                Ok(t) => t,
                Err(_) => return fail("Terminal connection failed"),
            };
            let url = c.terminal_url(&id, &ticket, tail, &attachment);
            let Ok((ws, _)) = tokio_tungstenite::connect_async(url).await else { return fail("Terminal connection failed") };
            let (mut sink, mut stream) = ws.split();
            loop {
                tokio::select! {
                    out = in_rx.recv() => match out {
                        Some(frame) => {
                            if sink.send(WsMessage::Binary(frame.into())).await.is_err() {
                                return fail("Terminal connection failed");
                            }
                        }
                        None => return,
                    },
                    msg = stream.next() => match msg {
                        Some(Ok(WsMessage::Binary(data))) => {
                            let data = data.to_vec();
                            apply(id.clone(), Box::new(move |st| st.process(&data)));
                        }
                        Some(Ok(WsMessage::Text(text))) => {
                            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                            let att = attachment.clone();
                            apply(id.clone(), Box::new(move |st| handle_message(st, &v, &att)));
                        }
                        Some(Ok(WsMessage::Close(_))) | None => {
                            apply(id.clone(), Box::new(|st| {
                                if !st.exited {
                                    st.failure = Some("Terminal disconnected".into());
                                }
                                st.attached = false;
                            }));
                            return;
                        }
                        Some(Err(_)) => return fail("Terminal connection failed"),
                        _ => {}
                    }
                }
            }
        });
    }

    /// Draw the whole terminal dock: every pane of the session's split layout at once,
    /// each with its own header, divider, PTY size and attachment. Returns the focused
    /// pane's cursor (unfocused panes never show one).
    pub fn draw_terminal_dock(&mut self, buf: &mut Buffer, area: Rect, t: &Theme, sid: &str) -> Option<(u16, u16)> {
        self.ensure_terminal_layout(sid);
        // The divider gaps keep this fill; panes paint over their own rects.
        fill(buf, area, t.border.tui_or_reset());
        let layout = self.terminal_layouts.get(sid).cloned().unwrap_or_default();
        let leaves = layout.leaves();
        let focused_leaf = layout.focused_leaf();
        let mut rects = Vec::new();
        if let Some(root) = &layout.root {
            layout_rects(root, area, &mut rects);
        }
        self.terminal_pane_rects = rects.clone();
        // Attach every visible PTY, not just the focused one: a split pane is live.
        for leaf in &leaves {
            if !is_pending(leaf) {
                self.attach_terminal(leaf);
            }
        }
        let (list, _) = self.session_terminals(sid);
        let mut cursor = None;
        for (i, (leaf, rect)) in rects.iter().enumerate() {
            let is_focused = focused_leaf.as_deref() == Some(leaf.as_str());
            let title = if is_pending(leaf) {
                "starting terminal…".to_string()
            } else {
                list.iter()
                    .find(|x| x.get("id").and_then(|v| v.as_str()) == Some(leaf.as_str()))
                    .and_then(|x| {
                        x.get("foregroundProcess")
                            .and_then(|v| v.as_str())
                            .or_else(|| x.get("title").and_then(|v| v.as_str()))
                            .map(|v| v.to_string())
                    })
                    .unwrap_or_else(|| "Terminal".to_string())
            };
            let short: String = if is_pending(leaf) {
                String::new()
            } else {
                leaf.chars().rev().take(6).collect::<String>().chars().rev().collect()
            };
            let header = pane_header(i + 1, leaves.len(), &title, &short, is_focused, self.right_focus, rect.width);
            if let Some(c) = self.draw_terminal_pane(buf, *rect, t, leaf, &header, is_focused) {
                cursor = Some(c);
            }
        }
        cursor
    }

    /// Draw one pane into `area`: header row, then the PTY screen below it, with the
    /// accent focus edge in the left margin column.
    fn draw_terminal_pane(&mut self, buf: &mut Buffer, area: Rect, t: &Theme, leaf: &str, header: &str, is_focused: bool) -> Option<(u16, u16)> {
        if area.is_empty() {
            return None;
        }
        fill(buf, area, t.background.raised.base.tui_or_reset());
        let dark = self.themes.effective_mode() == crate::theme::Mode::Dark;
        let focused = is_focused && self.right_focus;
        // Header: who this pane is, whether it has the keyboard, and how to move.
        let header_style = if focused {
            fg(t.accent(200)).bg(t.background.raised.base.tui_or_reset()).add_modifier(Modifier::BOLD)
        } else if is_focused {
            fg(t.text.base).bg(t.background.raised.base.tui_or_reset())
        } else {
            fg(t.text.muted).bg(t.background.raised.base.tui_or_reset()).add_modifier(Modifier::DIM)
        };
        if area.width > 1 {
            put(buf, area.x + 1, area.y, header, header_style, area.width.saturating_sub(1) as usize);
        }
        let mut cursor = None;
        if is_pending(leaf) {
            if area.height > 1 && area.width > 1 {
                put(
                    buf,
                    area.x + 1,
                    area.y + 1,
                    "starting…",
                    fg(t.text.muted).bg(t.background.raised.base.tui_or_reset()),
                    area.width.saturating_sub(1) as usize,
                );
            }
        } else if let Some(st) = self.terminal_states.get_mut(leaf) {
            if let Some(f) = st.failure.clone() {
                if area.height > 1 && area.width > 1 {
                    put(buf, area.x + 1, area.y + 1, &f, fg(t.text.feedback.error.base).bg(t.background.raised.base.tui_or_reset()), area.width.saturating_sub(1) as usize);
                }
            } else {
                // Each PTY is resized to its own pane's inner size.
                let cols = area.width.saturating_sub(2).max(1);
                let rows = area.height.saturating_sub(1).max(1);
                if st.size != (cols, rows) {
                    st.size = (cols, rows);
                    if st.controller && st.restored {
                        st.interact();
                    }
                }
                if area.height > 1 {
                    let inner = Rect::new(area.x + 1, area.y + 1, area.width.saturating_sub(1), area.height - 1);
                    cursor = render_screen(buf, inner, st.parser.screen(), t, dark, focused);
                }
            }
        }
        if !focused {
            // Unfocused panes are visibly dimmed; the focused one is the only bright pane.
            for y in area.y..area.bottom() {
                for x in area.x..area.right() {
                    buf[(x, y)].modifier.insert(Modifier::DIM);
                }
            }
        }
        // Focus edge: an accent bar in the pane's left margin column, visible even when
        // the program hides its cursor. Focus decides typing and copy, so it must never
        // be ambiguous. The glyph is a space, so selection/copy extraction stays clean.
        let style = if focused {
            Style::default().bg(t.accent(200).tui())
        } else {
            Style::default().bg(t.background.raised.base.tui_or_reset())
        };
        for y in area.y..area.bottom() {
            put(buf, area.x, y, " ", style, 1);
        }
        cursor
    }

    /// A visible terminal owns the keyboard: focused, and nothing modal sits above it. Keys
    /// (`terminal_key`) and paste both ask this, so they cannot disagree about who owns the input.
    pub fn terminal_focused(&self) -> bool {
        // A focused placeholder counts too: its keys are swallowed by the pane (leader
        // escapes aside) instead of leaking into the chat while the PTY starts.
        self.right_focus && self.dialogs.is_empty() && self.terminal_dock_visible()
    }

    /// Forward a key to the focused terminal; false when not applicable.
    ///
    /// A focused pane owns every key, the leader included: it is a separate space the user focused
    /// on purpose, and a leader that silently swallowed (a key lots of programs use themselves)
    /// would make it unusable. The leader is still *sent* to the PTY here, but it also seeds a
    /// pane-originated pending sequence (`terminal_leader_pending`). On the follower, only the
    /// narrow allowlist below may fire an app command — `pane.focus.left` to escape to the
    /// chat, `pane.focus.right` to stay, `terminal.close` / `terminal.toggle` to close the
    /// dock, `terminal.next` / `previous` / `new` / `select` to walk the session's
    /// terminals, the split/pane-close/directional-focus commands, and `copy.mode` to copy
    /// from the pane by keyboard.
    /// Every other follower clears the
    /// pending sequence and goes to the shell, so the rest of the leader map stays out of the pane.
    /// A half-typed app sequence (one that started in the chat) still finishes in the app, because
    /// the pane never claims a key while `pending_keys` already holds one.
    pub fn terminal_key(&mut self, s: &Stroke) -> bool {
        // A pending sequence whose leader came from the chat is the app's, not ours.
        if self.terminal_leader_pending && self.pending_keys.is_empty() {
            self.terminal_leader_pending = false;
        }
        // If focus moved (a dialog opened, the pane was closed) while the leader was pending, drop
        // the sequence rather than let an arbitrary follower fire a leader binding after the fact.
        if self.terminal_leader_pending && !self.terminal_focused() {
            self.terminal_leader_pending = false;
            self.pending_keys.clear();
            self.pending_deadline = None;
            return false;
        }
        if self.terminal_leader_pending {
            let mut seq = self.pending_keys.clone();
            seq.push(s.clone());
            let escape = [
                "pane.focus.left",
                "pane.focus.right",
                "terminal.close",
                "terminal.toggle",
                "terminal.next",
                "terminal.previous",
                "terminal.new",
                "terminal.select",
                "terminal.split.side",
                "terminal.split.stack",
                "terminal.pane.close",
                "terminal.focus.left",
                "terminal.focus.down",
                "terminal.focus.up",
                "terminal.focus.right",
                "copy.mode",
            ]
                .into_iter()
                .any(|id| self.keybinds.match_command(id, &seq) == Match::Full);
            self.terminal_leader_pending = false;
            if escape {
                // Leave `pending_keys` for `on_key` to dispatch: it rebuilds `seq` from it.
                return false;
            }
            self.pending_keys.clear();
            self.pending_deadline = None;
            let Some(pty) = self.terminal_visible() else { return true };
            let Some(bytes) = encode_key(s) else { return true };
            if let Some(st) = self.terminal_states.get_mut(&pty) {
                st.input(&bytes);
            }
            return true;
        }
        if !self.terminal_focused() {
            return false;
        }
        if !self.pending_keys.is_empty() {
            return false;
        }
        let pty = self.terminal_visible();
        let Some(bytes) = encode_key(s) else { return true };
        if self.keybinds.is_leader(s) {
            // Send it as an ordinary key (ctrl+space is NUL), then arm the escape hatch. The
            // follower decides whether this was a shell chord or one of the allowlisted exits.
            if let Some(pty) = &pty
                && let Some(st) = self.terminal_states.get_mut(pty)
            {
                st.input(&bytes);
            }
            self.pending_keys = vec![s.clone()];
            self.pending_deadline = Some(std::time::Instant::now().checked_add(std::time::Duration::from_millis(self.keybinds.leader_timeout_ms)).unwrap_or(std::time::Instant::now()));
            self.terminal_leader_pending = true;
            return true;
        }
        if let Some(pty) = &pty
            && let Some(st) = self.terminal_states.get_mut(pty)
        {
            st.input(&bytes);
        }
        true
    }

    /// The focused real terminal of the current session, if any. A focused placeholder
    /// is not a terminal yet, so this is `None` while it loads (typing is swallowed by
    /// `terminal_key`, never redirected to another pane or the chat).
    pub fn terminal_visible(&self) -> Option<String> {
        if !self.terminal_open {
            return None;
        }
        let sid = self.session_id()?;
        match self.terminal_layouts.get(sid) {
            Some(layout) if !layout.leaves().is_empty() => layout.focused_leaf().filter(|f| !is_pending(f)),
            _ => self.session_terminals(sid).1,
        }
    }

    pub fn pane_width(&self, available: u16) -> u16 {
        let half = (available / 2).max(1);
        let w = self.pane_pref.unwrap_or(half);
        // `clampSessionPaneWidth`: max(min(24, half), min(w, max(half, total - 44))).
        24.min(half).max(w.min(half.max(available.saturating_sub(44))))
    }
}

/// `decodePersistentPtyMessage` (`@opencode/client/solid` `PersistentPtyMessage`, 2.2.5): a message that does not
/// match its type's schema is ignored entirely. Only the fields clients read are declared; others pass.
pub fn valid_message(v: &Value) -> bool {
    let number = |k: &str| v.get(k).is_some_and(|x| x.is_number());
    let string = |k: &str| v.get(k).is_some_and(|x| x.is_string());
    // `Schema.optional(X)`: absent, or an X.
    let optional = |k: &str, ok: &dyn Fn(&Value) -> bool| v.get(k).is_none_or(ok);
    let positive_int = |x: Option<&Value>| x.and_then(|x| x.as_f64()).is_some_and(|f| f > 0.0 && f.fract() == 0.0);
    match v.get("type").and_then(|t| t.as_str()) {
        Some("attached") => {
            optional("inputProtocol", &|x| x.is_number())
                && positive_int(v.pointer("/info/size/cols"))
                && positive_int(v.pointer("/info/size/rows"))
                && optional("role", &|x| matches!(x.as_str(), Some("controller" | "observer")))
        }
        Some("replay_complete") => true,
        Some("resized") => number("cols") && number("rows") && string("checkpoint"),
        Some("controller_changed") => optional("attachmentID", &|x| x.is_null() || x.is_string()),
        Some("exited") => optional("exitCode", &|x| x.is_null() || x.is_number()),
        Some("title_changed") => string("title"),
        Some("foreground_process_changed") => v.get("process").is_some_and(|x| x.is_null() || x.is_string()),
        _ => false,
    }
}

fn handle_message(st: &mut TermState, v: &Value, attachment: &str) {
    if !valid_message(v) {
        return;
    }
    let size = |x: Option<&Value>| x.and_then(|x| x.as_f64()).map(|f| f as u16).unwrap_or(0);
    match v.get("type").and_then(|t| t.as_str()) {
        Some("attached") => {
            if v.get("inputProtocol").and_then(|p| p.as_i64()) != Some(1) {
                st.failure = Some("Persistent terminal server is out of date; restart OpenCode".into());
                return;
            }
            st.set_size(size(v.pointer("/info/size/rows")), size(v.pointer("/info/size/cols")));
            st.controller = v.get("role").and_then(|r| r.as_str()) == Some("controller");
            st.attached = true;
        }
        Some("replay_complete") => {
            st.restored = true;
            let pending = std::mem::take(&mut st.pending);
            if pending.is_empty() {
                st.interact();
            }
            for p in pending {
                st.input(&p);
            }
        }
        Some("resized") => {
            st.set_size(size(v.get("rows")), size(v.get("cols")));
            use base64::Engine;
            if let Some(cp) = v.get("checkpoint").and_then(|c| c.as_str()).and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok()) {
                st.process(b"\x1bc");
                st.process(&cp);
            }
        }
        Some("exited") => st.exited = true,
        Some("controller_changed") => {
            let previous = st.controller;
            st.controller = v.get("attachmentID").and_then(|a| a.as_str()) == Some(attachment);
            if st.controller && !previous && st.restored {
                st.interact();
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_keys() {
        assert_eq!(interaction_frame(80, 24, None), vec![0, 0, 80, 0, 24]);
        assert_eq!(interaction_frame(300, 2, Some(b"a")), vec![1, 1, 44, 0, 2, b'a']);
        assert_eq!(encode_key(&Stroke::ctrl("c")), Some(vec![3]));
        assert_eq!(encode_key(&Stroke::key("return")), Some(b"\r".to_vec()));
        assert_eq!(encode_key(&Stroke::key("up")), Some(b"\x1b[A".to_vec()));
        let mut s = Stroke::key("x");
        s.meta = true;
        assert_eq!(encode_key(&s), Some(b"\x1bx".to_vec()));
        // A leader is an ordinary key in the pane: ctrl+space is NUL, the old ctrl+x was ^X.
        assert_eq!(encode_key(&Stroke::ctrl("space")), Some(b"\x00".to_vec()));
        assert_eq!(encode_key(&Stroke::ctrl("x")), Some(b"\x18".to_vec()));
        // The escape path into the pane is untouched by that.
        assert_eq!(encode_key(&Stroke::key("escape")), Some(b"\x1b".to_vec()));
    }

    // ---- a focused terminal is its own space: paste and the leader ------------------------------

    /// An app with a session and one selected, focused terminal. Without a tokio runtime the
    /// attachment stops after inserting the state, so `pending` queues what would be sent.
    fn terminal_app() -> App {
        let mut a = super::super::tests::app();
        let sid = super::super::tests::session(&mut a);
        a.terminal_open = true;
        a.terminal_lists.insert(sid.clone(), vec![serde_json::json!({"id": "pty_1", "title": "Terminal", "sessionID": sid})]);
        a.select_terminal(&sid, Some("pty_1"));
        assert!(a.right_focus && a.terminal_focused());
        a
    }

    fn sent(a: &App) -> Vec<u8> {
        a.terminal_states["pty_1"].pending.last().cloned().unwrap_or_default()
    }

    #[test]
    fn a_paste_payload_wraps_only_when_the_program_asked() {
        assert_eq!(paste_payload("hello", false), b"hello".to_vec());
        assert_eq!(paste_payload("hello", true), b"\x1b[200~hello\x1b[201~".to_vec());
        // Byte-faithful otherwise: newlines are kept, not collapsed.
        assert_eq!(paste_payload("a\nb", false), b"a\nb".to_vec());
    }

    #[test]
    fn a_paste_with_the_terminal_focused_goes_to_the_pane_not_the_composer() {
        let mut a = terminal_app();
        a.paste("hello");
        assert_eq!(a.editor.text, "", "the composer must stay untouched");
        assert_eq!(sent(&a), b"hello".to_vec());
    }

    #[test]
    fn a_focused_terminal_gets_the_bracketed_paste_it_asked_for() {
        let mut a = terminal_app();
        a.paste("hi");
        assert_eq!(sent(&a), b"hi".to_vec(), "no wrappers until the program asks");
        a.terminal_states.get_mut("pty_1").unwrap().process(b"\x1b[?2004h");
        assert!(a.terminal_states["pty_1"].parser.screen().bracketed_paste());
        a.paste("hi");
        assert_eq!(sent(&a), b"\x1b[200~hi\x1b[201~".to_vec());
        a.terminal_states.get_mut("pty_1").unwrap().process(b"\x1b[?2004l");
        a.paste("hi");
        assert_eq!(sent(&a), b"hi".to_vec(), "and it stops asking");
    }

    #[test]
    fn a_paste_without_the_terminal_focused_still_reaches_the_composer() {
        let mut a = terminal_app();
        a.right_focus = false;
        a.paste("hello");
        assert!(a.editor.text.contains("hello"), "got {:?}", a.editor.text);
    }

    #[test]
    fn a_dialog_over_a_focused_terminal_still_takes_the_paste() {
        use crate::ui::dialog::{Body, Dialog, PromptDialog};
        let mut a = terminal_app();
        a.dialogs.push(Dialog::new("test", Body::Prompt(PromptDialog::new("Name", "", ""))));
        a.paste("hello");
        assert!(a.terminal_states["pty_1"].pending.is_empty(), "the pane is behind the dialog");
        let Some(Body::Prompt(p)) = a.dialogs.last().map(|d| &d.body) else { panic!("prompt dialog") };
        assert_eq!(p.value, "hello");
    }

    #[test]
    fn leader_reaches_the_focused_terminal_instead_of_the_leader() {
        let mut a = terminal_app();
        let leader = a.keybinds.leader.clone();
        assert_eq!(leader, Stroke::ctrl("space"), "the default leader is the key under test");
        assert!(a.keybinds.is_leader(&leader));
        a.on_key(leader.clone());
        assert_eq!(sent(&a), b"\x00".to_vec(), "the leader still reaches the shell");
        assert_eq!(a.pending_keys, vec![leader.clone()], "the pane seeded the escape sequence");
        assert!(a.terminal_leader_pending);
        // A second leader is an ordinary follower: it goes to the shell, not to the keymap.
        a.on_key(leader);
        assert_eq!(sent(&a), b"\x00".to_vec(), "a bare leader still reaches the shell");
        assert!(a.pending_keys.is_empty() && !a.terminal_leader_pending);
        assert!(a.terminal_focused(), "the pane kept focus");
        // `escape` still reaches the pane as a plain key.
        a.on_key(Stroke::key("escape"));
        assert_eq!(sent(&a), b"\x1b".to_vec());
    }

    #[test]
    fn pane_leader_left_returns_focus_to_the_chat() {
        let mut a = terminal_app();
        a.on_key(a.keybinds.leader.clone());
        a.on_key(Stroke::key("left"));
        assert!(!a.right_focus, "the leader-left sequence escaped to the prompt");
        assert!(a.pending_keys.is_empty() && !a.terminal_leader_pending);
        assert_eq!(sent(&a), b"\x00".to_vec(), "only the leader went to the shell");
    }

    #[test]
    fn pane_leader_up_closes_the_pane() {
        let mut a = terminal_app();
        a.on_key(a.keybinds.leader.clone());
        a.on_key(Stroke::key("up"));
        assert_eq!(a.terminal_visible(), None, "leader-up closed the terminal");
        assert!(!a.right_focus);
        assert!(a.pending_keys.is_empty() && !a.terminal_leader_pending);
    }

    #[test]
    fn pane_leader_t_closes_the_focused_pane() {
        let mut a = terminal_app();
        a.on_key(a.keybinds.leader.clone());
        a.on_key(Stroke::key("t"));
        assert_eq!(a.terminal_visible(), None, "the toggle-close case stayed reachable");
        assert!(!a.right_focus);
    }

    #[test]
    fn pane_leader_other_followers_still_reach_the_shell() {
        let mut a = terminal_app();
        let sid = a.session_id().unwrap().to_string();
        a.on_key(a.keybinds.leader.clone());
        a.on_key(Stroke::key("b"));
        assert_eq!(sent(&a), b"b".to_vec(), "an unlisted follower was forwarded as a plain key");
        assert!(a.terminal_focused(), "the leader-b binding did not steal focus");
        assert!(a.dialogs.is_empty());
        assert_eq!(a.view_of(&sid).and_then(|v| v.sidebar_open), None, "the sidebar binding did not fire");
        assert!(a.pending_keys.is_empty() && !a.terminal_leader_pending);
    }

    #[test]
    fn leader_without_the_terminal_focused_is_still_the_leader() {
        let mut a = terminal_app();
        a.right_focus = false;
        let leader = a.keybinds.leader.clone();
        assert!(!a.terminal_key(&leader));
        a.on_key(leader.clone());
        assert_eq!(a.pending_keys, vec![leader], "the leader sequence starts");
        assert!(!a.terminal_leader_pending);
        assert!(a.terminal_states["pty_1"].pending.is_empty());
    }

    /// vt100 0.15 panics on these ordinary sequences after a resize (wrapped wide characters then
    /// erase-below; a cursor saved before the screen shrank, then restored and written at). The
    /// parser runs on the UI thread: the screen is reset instead of the TUI going down.
    #[test]
    fn emulator_panic_resets_the_screen() {
        let mut st = TermState::new("pty_1");
        st.process("\t\t\tx全角全角全角全角".as_bytes());
        st.set_size(40, 40);
        st.process(b"\x1b[J");
        st.process(b"after");
        assert!(st.parser.screen().contents().contains("after"));
        assert_eq!(st.parser.screen().size(), (40, 40));

        let mut st = TermState::new("pty_2");
        st.set_size(40, 40);
        st.process(b"\x1b[999;999H\x1b7");
        st.set_size(24, 40);
        st.process(b"\x1b8hello");
        st.process(b"\x1b[Hok");
        assert_eq!(st.parser.screen().size(), (24, 40));
        assert!(st.parser.screen().contents().starts_with("ok"));

        // Zero sizes from the server are clamped.
        st.set_size(0, 0);
        st.process(b"x");
        assert_eq!(st.parser.screen().size(), (1, 1));
    }

    #[test]
    fn renders_screen() {
        let doc: serde_json::Value = serde_json::from_str(crate::theme::OPENCODE_V2).unwrap();
        let t = crate::theme::resolve::resolve_document(&doc, crate::theme::Mode::Dark).unwrap();
        let mut p = vt100::Parser::new(3, 10, 0);
        p.process(b"hi \x1b[31mred\x1b[0m");
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        render_screen(&mut buf, Rect::new(0, 0, 10, 3), p.screen(), &t, true, false);
        assert_eq!(buf[(0, 0)].symbol(), "h");
        assert_eq!(buf[(3, 0)].fg, terminal_palette(&t, true)[1].tui());
        assert_eq!(terminal_palette(&t, true)[1].hex(), "#e06c75");
        assert_eq!(buf[(1, 0)].bg, t.background.raised.base.tui());
        // `text.faint` defaults to the muted text.
        assert_eq!(t.text.faint, t.text.muted);
    }

    #[test]
    fn transparent_raised_background_keeps_the_terminal_background() {
        let doc: serde_json::Value = serde_json::from_str(crate::theme::OPENCODE_V2).unwrap();
        let mut t = crate::theme::resolve::resolve_document(&doc, crate::theme::Mode::Dark).unwrap();
        t.background.raised.base.a = 0;
        let mut p = vt100::Parser::new(3, 10, 0);
        p.process(b"hi \x1b[41mred\x1b[0m");
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        render_screen(&mut buf, Rect::new(0, 0, 10, 3), p.screen(), &t, true, false);
        assert_eq!(buf[(0, 0)].bg, ratatui::style::Color::Reset);
        assert_eq!(buf[(5, 2)].bg, ratatui::style::Color::Reset);
        // Explicit cell colors still paint.
        assert_eq!(buf[(3, 0)].bg, terminal_palette(&t, true)[1].tui());
    }

    // ---- the multiplexer: splits, pane focus, close, per-pane copy --------------------------

    fn shift(key: &str) -> Stroke {
        let mut s = Stroke::key(key);
        s.shift = true;
        s
    }

    fn meta(key: &str) -> Stroke {
        let mut s = Stroke::key(key);
        s.meta = true;
        s
    }

    /// Leader, then `key` — the keystroke a user types, from chat or terminal alike.
    fn press(a: &mut App, key: Stroke) {
        let leader = a.keybinds.leader.clone();
        a.on_key(leader);
        a.on_key(key);
    }

    /// An app whose session has `n` terminals in a side-by-side layout, first focused.
    fn split_app(n: usize) -> (App, String) {
        let mut a = super::super::tests::app();
        let sid = super::super::tests::session(&mut a);
        a.terminals_available = true;
        a.terminal_lists.insert(
            sid.clone(),
            (1..=n)
                .map(|i| serde_json::json!({"id": format!("pty_{i}"), "title": format!("Terminal {i}"), "sessionID": sid}))
                .collect(),
        );
        a.terminal_open = true;
        a.select_terminal(&sid, Some("pty_1"));
        let mut root = TermNode::Leaf("pty_1".into());
        for i in 2..=n {
            root.split_leaf(&format!("pty_{}", i - 1), SplitDir::Side, &format!("pty_{i}"));
            a.attach_terminal(&format!("pty_{i}"));
        }
        a.terminal_layouts.insert(sid.clone(), TermLayout { root: Some(root), focused: Some("pty_1".into()) });
        (a, sid)
    }

    fn leaves(a: &App, sid: &str) -> Vec<String> {
        a.terminal_layouts.get(sid).map(|l| l.leaves()).unwrap_or_default()
    }

    #[test]
    fn layout_geometry_nests_and_degrades_at_tiny_sizes() {
        // side(1, stack(2, 3)): 1 takes the left half, 2/3 share the right.
        let mut root = TermNode::Leaf("pty_1".into());
        root.split_leaf("pty_1", SplitDir::Side, "pty_2");
        root.split_leaf("pty_2", SplitDir::Stack, "pty_3");
        let mut rects = Vec::new();
        layout_rects(&root, Rect::new(10, 0, 101, 41), &mut rects);
        assert_eq!(rects.len(), 3);
        let (r1, r2, r3) = (rects[0].1, rects[1].1, rects[2].1);
        assert_eq!((r1.x, r1.width, r1.height), (10, 50, 41));
        assert_eq!((r2.x, r2.y, r2.width, r2.height), (61, 0, 50, 20));
        assert_eq!((r3.x, r3.y, r3.width, r3.height), (61, 21, 50, 20));
        // No overlap, everything inside the dock.
        for (_, r) in &rects {
            assert!(r.x >= 10 && r.right() <= 111 && r.bottom() <= 41, "{r:?}");
        }
        // Tiny areas: panes shrink to a cell, never overlap or panic.
        let mut tiny = Vec::new();
        layout_rects(&root, Rect::new(0, 0, 3, 2), &mut tiny);
        assert_eq!(tiny.len(), 3);
        for (_, r) in &tiny {
            assert!(r.right() <= 3 && r.bottom() <= 2, "{r:?}");
        }
        let mut zero = Vec::new();
        layout_rects(&root, Rect::new(0, 0, 0, 0), &mut zero);
        assert!(zero.iter().all(|(_, r)| r.is_empty()));
        // Removing a leaf collapses its split; removing all empties the tree.
        let root = root.remove_leaf("pty_2").unwrap();
        assert_eq!(root, TermNode::Split {
            dir: SplitDir::Side,
            first: Box::new(TermNode::Leaf("pty_1".into())),
            second: Box::new(TermNode::Leaf("pty_3".into())),
        });
        assert!(root.remove_leaf("pty_1").unwrap().remove_leaf("pty_3").is_none());
        // Persisted form round-trips and drops stale ids.
        let json = TermNode::Split {
            dir: SplitDir::Stack,
            first: Box::new(TermNode::Leaf("pty_1".into())),
            second: Box::new(TermNode::Leaf("pty_gone".into())),
        }
        .to_json();
        let back = TermNode::from_json(&json, &|id| id == "pty_1", 0).unwrap();
        assert_eq!(back, TermNode::Leaf("pty_1".into()));
    }

    #[test]
    fn split_commands_work_from_chat_and_from_the_terminal() {
        let (mut a, sid) = split_app(1);
        // Ordinary typing is not a split: `d` reaches the shell.
        a.on_key(Stroke::key("d"));
        assert_eq!(sent(&a), b"d".to_vec());
        assert_eq!(leaves(&a, &sid), ["pty_1"]);
        // From the chat: leader d splits side by side with a placeholder pane.
        a.right_focus = false;
        press(&mut a, Stroke::key("d"));
        let ls = leaves(&a, &sid);
        assert_eq!(ls.len(), 2, "split added a pane: {ls:?}");
        assert_eq!(ls[0], "pty_1");
        assert!(is_pending(&ls[1]), "the new pane is a placeholder until its PTY arrives");
        assert!(a.right_focus, "the dock takes the keyboard");
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"), "focus stays until the PTY arrives");
        // From the focused terminal: leader shift+d splits stacked (nested).
        press(&mut a, shift("d"));
        let ls = leaves(&a, &sid);
        assert_eq!(ls.len(), 3, "nested split: {ls:?}");
        assert!(a.terminal_focused());
        // The leader itself still reached the shell, the follower did not.
        assert_eq!(sent(&a), b"\x00".to_vec());
    }

    #[test]
    fn split_with_no_terminal_creates_the_first_and_swallows_typing() {
        let mut a = super::super::tests::app();
        let sid = super::super::tests::session(&mut a);
        a.terminals_available = true;
        press(&mut a, Stroke::key("d"));
        let ls = leaves(&a, &sid);
        assert_eq!(ls.len(), 1);
        assert!(is_pending(&ls[0]));
        assert!(a.right_focus && a.terminal_dock_visible());
        assert_eq!(a.terminal_visible(), None, "no PTY yet");
        // Typing while it loads goes nowhere — never into the chat composer.
        a.on_key(Stroke::key("x"));
        a.paste("hello");
        assert_eq!(a.editor.text, "");
        // Leader left returns to the chat, where typing works again.
        press(&mut a, Stroke::key("left"));
        assert!(!a.right_focus);
        a.on_key(Stroke::key("x"));
        assert!(a.editor.text.contains('x'), "got {:?}", a.editor.text);
    }

    #[test]
    fn pane_cycle_and_directional_focus() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let (mut a, sid) = split_app(3);
        // side(1, stack(2, 3))
        let mut root = TermNode::Leaf("pty_1".into());
        root.split_leaf("pty_1", SplitDir::Side, "pty_2");
        root.split_leaf("pty_2", SplitDir::Stack, "pty_3");
        a.terminal_layouts.insert(sid.clone(), TermLayout { root: Some(root), focused: Some("pty_1".into()) });
        let mut term = Terminal::new(TestBackend::new(180, 44)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        assert_eq!(a.terminal_pane_rects.len(), 3, "all panes drawn at once");
        // Every pane has a header naming it; the focused one is marked.
        let buf = term.backend().buffer().clone();
        let screen: String = (0..44)
            .map(|y| (0..180).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        for needle in ["● 1/3 Terminal 1", "○ 2/3 Terminal 2", "○ 3/3 Terminal 3"] {
            assert!(screen.contains(needle), "missing {needle:?}:\n{screen}");
        }
        // Cycle with leader ] / [ from inside the terminal.
        press(&mut a, Stroke::key("]"));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_2"));
        press(&mut a, Stroke::key("]"));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_3"));
        press(&mut a, Stroke::key("["));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_2"));
        // Directional: j down to 3, k up to 2, h left to 1.
        press(&mut a, Stroke::key("j"));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_3"));
        press(&mut a, Stroke::key("k"));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_2"));
        press(&mut a, Stroke::key("h"));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"));
        // Right is leader alt+l (leader l is the session list).
        press(&mut a, meta("l"));
        assert!(matches!(a.terminal_visible().as_deref(), Some("pty_2" | "pty_3")), "got {:?}", a.terminal_visible());
        press(&mut a, Stroke::key("h"));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"));
        // Left past the leftmost pane returns to the chat; a directional key from the
        // chat re-enters the dock on its focused pane.
        press(&mut a, Stroke::key("h"));
        assert!(!a.right_focus, "h at the left edge exits to the chat");
        press(&mut a, Stroke::key("j"));
        assert!(a.right_focus, "directional from chat enters the terminal");
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"));
        // Leader right/left still switch chat <-> terminal with the layout intact.
        press(&mut a, Stroke::key("left"));
        assert!(!a.right_focus);
        press(&mut a, Stroke::key("right"));
        assert!(a.right_focus);
        assert_eq!(leaves(&a, &sid), ["pty_1", "pty_2", "pty_3"]);
    }

    #[test]
    fn close_pane_keeps_the_terminal_running_for_the_picker() {
        let (mut a, sid) = split_app(2);
        a.focus_terminal_leaf(&sid, "pty_2");
        // From the focused terminal: leader shift+w removes the pane only.
        press(&mut a, shift("w"));
        assert_eq!(leaves(&a, &sid), ["pty_1"]);
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"), "focus moves to the neighbour");
        assert!(a.right_focus);
        // The PTY was not killed: it is still in the session's terminal list and
        // selecting it (the picker path) brings it back, replacing the focused pane.
        assert_eq!(a.session_terminals(&sid).0.len(), 2);
        a.select_terminal(&sid, Some("pty_2"));
        assert_eq!(leaves(&a, &sid), ["pty_2"]);
        // Selecting a terminal that already has a pane focuses it, layout untouched.
        a.terminal_layouts.insert(
            sid.clone(),
            TermLayout {
                root: Some(TermNode::Split {
                    dir: SplitDir::Side,
                    first: Box::new(TermNode::Leaf("pty_1".into())),
                    second: Box::new(TermNode::Leaf("pty_2".into())),
                }),
                focused: Some("pty_2".into()),
            },
        );
        a.select_terminal(&sid, Some("pty_1"));
        assert_eq!(leaves(&a, &sid), ["pty_1", "pty_2"]);
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"));
        // Closing the last pane closes the dock and returns focus to the chat.
        press(&mut a, shift("w"));
        assert_eq!(leaves(&a, &sid), ["pty_2"]);
        press(&mut a, shift("w"));
        assert!(leaves(&a, &sid).is_empty());
        assert!(!a.terminal_open && !a.right_focus);
    }

    #[test]
    fn typing_and_paste_land_in_the_focused_pane_only() {
        let (mut a, sid) = split_app(2);
        a.focus_terminal_leaf(&sid, "pty_2");
        a.on_key(Stroke::key("x"));
        a.paste("hi");
        assert!(a.terminal_states["pty_1"].pending.is_empty(), "the other pane got nothing");
        let got: Vec<Vec<u8>> = a.terminal_states["pty_2"].pending.clone();
        assert_eq!(got, [b"x".to_vec(), b"hi".to_vec()]);
        assert_eq!(a.editor.text, "", "the composer got nothing");
        press(&mut a, Stroke::key("["));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"));
        a.on_key(Stroke::key("y"));
        assert_eq!(a.terminal_states["pty_1"].pending.last().cloned(), Some(b"y".to_vec()));
    }

    #[test]
    fn per_pane_copy_bounds_and_ctrl_c_ownership() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let (mut a, sid) = split_app(2);
        let mut term = Terminal::new(TestBackend::new(180, 44)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        a.terminal_states.get_mut("pty_1").unwrap().process(b"PANE-ONE-TEXT\r\n");
        a.terminal_states.get_mut("pty_2").unwrap().process(b"PANE-TWO-TEXT\r\n");
        term.draw(|f| a.draw(f)).unwrap();
        let rects = a.terminal_pane_rects.clone();
        assert_eq!(rects.len(), 2);
        let (r1, r2) = (rects[0].1, rects[1].1);
        assert!(r2.x > r1.x, "side by side: {r1:?} {r2:?}");
        let mouse = |kind, x, y| MouseEvent { kind, column: x, row: y, modifiers: KeyModifiers::NONE };
        // Click pane 2: it takes focus. Drag inside it: bounds are pane 2 only.
        a.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), r2.x + 1, r2.y + 1));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_2"), "click focuses that pane");
        a.on_mouse(mouse(MouseEventKind::Drag(MouseButton::Left), r2.x + 1, r2.y + 3));
        assert_eq!(a.selection.as_ref().and_then(|s| s.bounds), Some(pane_content_rect(r2)), "bounds exclude the header row");
        term.draw(|f| a.draw(f)).unwrap();
        let text = a.selection_text().expect("the drag copies");
        assert!(text.contains("PANE-TWO-TEXT"), "got {text:?}");
        assert!(!text.contains("PANE-ONE-TEXT"), "the other pane leaked: {text:?}");
        // Ctrl+C with the focused pane's own selection copies, no SIGINT.
        let before = a.terminal_states["pty_2"].pending.len();
        a.on_key(Stroke::ctrl("c"));
        assert_eq!(a.terminal_states["pty_2"].pending.len(), before, "no SIGINT after copying");
        assert!(a.selection.is_none());
        // A stale other-pane selection must not steal Ctrl+C: focus pane 1 with a
        // pane-2 selection still recorded, Ctrl+C is SIGINT to pane 1.
        a.selection = Some(super::super::selection::Selection {
            anchor: (r2.x + 1, r2.y + 1),
            focus: (r2.x + 5, r2.y + 3),
            dragged: true,
            active: false,
            bounds: Some(pane_content_rect(r2)),
        });
        a.focus_terminal_leaf(&sid, "pty_1");
        // focus change cleared it; replant to prove the key path itself also guards.
        a.selection = Some(super::super::selection::Selection {
            anchor: (r2.x + 1, r2.y + 1),
            focus: (r2.x + 5, r2.y + 3),
            dragged: true,
            active: false,
            bounds: Some(pane_content_rect(r2)),
        });
        a.on_key(Stroke::ctrl("c"));
        assert_eq!(a.terminal_states["pty_1"].pending.last().cloned(), Some(vec![3]), "SIGINT to the focused pane");
        assert!(a.selection.is_none());
        // Alt+Escape is the program's (meta escape), not selection-clear: it reaches
        // the PTY even with the focused pane's own selection present.
        a.selection = Some(super::super::selection::Selection {
            anchor: (r1.x + 1, r1.y + 1),
            focus: (r1.x + 5, r1.y + 3),
            dragged: true,
            active: false,
            bounds: Some(pane_content_rect(r1)),
        });
        let mut alt_esc = Stroke::key("escape");
        alt_esc.meta = true;
        a.on_key(alt_esc);
        assert_eq!(a.terminal_states["pty_1"].pending.last().cloned(), Some(vec![0x1b, 0x1b]), "alt+escape reached the program");
        assert!(a.selection.is_none());
        // Wheel over pane 2 scrolls pane 2's scrollback, not pane 1's, focus unchanged.
        for i in 0..30 {
            a.terminal_states.get_mut("pty_2").unwrap().process(format!("line{i}\r\n").as_bytes());
        }
        term.draw(|f| a.draw(f)).unwrap();
        a.on_mouse(mouse(MouseEventKind::ScrollUp, r2.x + 2, r2.y + 2));
        assert!(a.terminal_states["pty_2"].parser.screen().scrollback() > 0, "hovered pane scrolled");
        assert_eq!(a.terminal_states["pty_1"].parser.screen().scrollback(), 0);
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"), "wheel does not steal focus");
        // Copy mode from the focused terminal is bounded to the focused pane.
        press(&mut a, Stroke::key("/"));
        let cm = a.copy_mode.as_ref().expect("copy mode entered from the terminal");
        assert_eq!(cm.area, pane_content_rect(r1), "copy mode bounds are the focused pane content, header excluded");
    }

    #[test]
    fn placeholder_failure_restores_the_previous_pane_and_close_cancels() {
        let (mut a, sid) = split_app(1);
        press(&mut a, Stroke::key("d"));
        let ls = leaves(&a, &sid);
        assert_eq!(ls.len(), 2);
        let placeholder = ls[1].clone();
        // Creation fails: placeholder removed, focus back on the original pane, toast shown.
        a.fail_terminal_placeholder(&sid, &placeholder, Some("pty_1"), None);
        assert_eq!(leaves(&a, &sid), ["pty_1"]);
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"));
        assert!(a.toast.is_some());
        // Closing a placeholder pane cancels it: its late arrival must not resurrect it.
        press(&mut a, Stroke::key("d"));
        let placeholder = leaves(&a, &sid)[1].clone();
        a.focus_terminal_leaf(&sid, &placeholder);
        press(&mut a, shift("w"));
        assert_eq!(leaves(&a, &sid), ["pty_1"]);
        assert!(a.terminal_cancelled.contains(&placeholder));
    }

#[test]
    fn explicit_sidebar_never_swallows_typing_into_an_invisible_dock() {
        // Regression: dock open + explicit sidebar (dock not drawn) + leader right
        // used to set right_focus with the sidebar still covering the panes.
        let (mut a, sid) = split_app(2);
        a.view_mut_of(&sid).sidebar_open = Some(true);
        a.right_focus = false;
        assert!(!a.terminal_dock_visible(), "the sidebar, not the dock, is drawn");
        a.right_focus = true;
        assert!(!a.terminal_focused(), "an undrawn dock never owns the keyboard");
        a.right_focus = false;
        press(&mut a, Stroke::key("right"));
        assert_eq!(a.view_of(&sid).and_then(|v| v.sidebar_open), None, "leader right takes the side back");
        assert!(a.terminal_dock_visible() && a.terminal_focused());
        // Same via leader t from the chat.
        press(&mut a, Stroke::key("left"));
        a.view_mut_of(&sid).sidebar_open = Some(true);
        assert!(!a.terminal_dock_visible());
        press(&mut a, Stroke::key("t"));
        assert_eq!(a.view_of(&sid).and_then(|v| v.sidebar_open), None);
        assert!(a.terminal_focused(), "leader t focuses a drawn dock");
    }

    #[test]
    fn pane_close_is_swallowed_while_the_dock_is_not_drawn() {
        let (mut a, sid) = split_app(2);
        // Dock hidden: leader shift+w must not eat a pane.
        a.set_terminal_dock_open(&sid, false);
        a.right_focus = false;
        press(&mut a, shift("w"));
        assert_eq!(leaves(&a, &sid), ["pty_1", "pty_2"], "hidden dock: nothing closed");
        assert_eq!(a.editor.text, "", "the follower did not leak into the composer");
        // Diff panel open over the dock: same.
        a.set_terminal_dock_open(&sid, true);
        a.open_panel("diff", &sid, super::super::panel::Presentation::Panel);
        a.set_terminal_dock_open(&sid, true);
        a.right_focus = false;
        assert!(!a.terminal_dock_visible());
        press(&mut a, shift("w"));
        assert_eq!(leaves(&a, &sid), ["pty_1", "pty_2"], "panel open: nothing closed");
    }

    #[test]
    fn pane_header_is_responsive_and_never_cuts_the_hint() {
        // Wide: full header with id and full hint.
        assert_eq!(
            pane_header(3, 3, "bash", "784609", true, true, 90),
            "● 3/3 bash · 784609  leader d split · ] pane · ← chat"
        );
        // Split-pane width (the 217 screenshot): id dropped, hint complete.
        let h = pane_header(3, 3, "bash", "784609", true, true, 44);
        assert_eq!(h, "● 3/3 bash · leader d split · ] pane");
        assert!(h.chars().count() <= 43);
        // Narrower still: shorter hint, then title only — never mid-phrase.
        assert_eq!(pane_header(3, 3, "bash", "784609", true, true, 30), "● 3/3 bash · leader d split");
        assert_eq!(pane_header(3, 3, "bash", "784609", true, true, 20), "● 3/3 bash");
        assert_eq!(pane_header(2, 3, "bash", "596618", true, false, 44), "● 2/3 bash · 596618  leader → terminal");
        assert_eq!(pane_header(1, 3, "bash", "779123", false, true, 18), "○ 1/3 bash");
        // Placeholder: no fake short id.
        assert_eq!(pane_header(1, 1, "starting terminal…", "", true, true, 90), "● 1/1 starting terminal…  leader d split · ] pane · ← chat");
    }

    #[test]
    fn split_guard_judges_the_resulting_pane_size() {
        let (mut a, sid) = split_app(1);
        // 20 cols would leave 9+10: refused, no placeholder, toast shown.
        a.terminal_pane_rects = vec![("pty_1".into(), Rect::new(0, 0, 20, 20))];
        press(&mut a, Stroke::key("d"));
        assert_eq!(leaves(&a, &sid), ["pty_1"], "resulting panes below 16 cols: refused");
        assert!(a.toast.is_some());
        // 33 cols leaves 16+16: allowed.
        a.terminal_pane_rects = vec![("pty_1".into(), Rect::new(0, 0, 33, 20))];
        press(&mut a, Stroke::key("d"));
        assert_eq!(leaves(&a, &sid).len(), 2, "resulting panes of 16 cols: allowed");
        // Stacked: 12 rows would leave 5+6 (below 6): refused; 13 leaves 6+6.
        let (mut a, sid) = split_app(1);
        a.terminal_pane_rects = vec![("pty_1".into(), Rect::new(0, 0, 60, 12))];
        press(&mut a, shift("d"));
        assert_eq!(leaves(&a, &sid), ["pty_1"], "resulting panes below 6 rows: refused");
        a.terminal_pane_rects = vec![("pty_1".into(), Rect::new(0, 0, 60, 13))];
        press(&mut a, shift("d"));
        assert_eq!(leaves(&a, &sid).len(), 2, "resulting panes of 6 rows: allowed");
        // No drawn frame yet: geometry falls back to the tree over the dock, so a
        // nominal dock still splits (and a tiny known dock still refuses).
        let (mut a, sid) = split_app(1);
        a.terminal_rect = Rect::new(0, 0, 20, 20);
        press(&mut a, Stroke::key("d"));
        assert_eq!(leaves(&a, &sid), ["pty_1"], "no rects: guard still applies from geometry");
    }

    #[test]
    fn placeholder_pane_is_keyboard_reachable_and_cancellable() {
        let (mut a, sid) = split_app(1);
        press(&mut a, Stroke::key("d"));
        let placeholder = leaves(&a, &sid)[1].clone();
        assert!(is_pending(&placeholder));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"), "focus stays while it loads");
        // Cycle lands on the placeholder; typing there is swallowed, not leaked.
        press(&mut a, Stroke::key("]"));
        assert_eq!(a.focused_terminal_leaf().as_deref(), Some(placeholder.as_str()));
        assert!(a.terminal_focused());
        a.on_key(Stroke::key("x"));
        a.paste("hello");
        assert_eq!(a.editor.text, "", "nothing leaked into the composer");
        assert!(a.terminal_states["pty_1"].pending.iter().all(|p| p != b"x" && p != b"hello"));
        // Leader shift+w cancels the placeholder itself, not the old pane.
        press(&mut a, shift("w"));
        assert_eq!(leaves(&a, &sid), ["pty_1"]);
        assert!(a.terminal_cancelled.contains(&placeholder));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"));
        // Directional focus reaches a placeholder too.
        press(&mut a, Stroke::key("d"));
        let placeholder = leaves(&a, &sid)[1].clone();
        press(&mut a, meta("l"));
        assert_eq!(a.focused_terminal_leaf().as_deref(), Some(placeholder.as_str()), "alt+l lands on the placeholder");
        press(&mut a, Stroke::key("h"));
        assert_eq!(a.terminal_visible().as_deref(), Some("pty_1"));
    }

    #[test]
    fn dock_open_state_persists_and_failure_in_a_left_session_is_quiet() {
        let (mut a, sid) = split_app(1);
        // Close the dock: persisted per session.
        a.right_focus = false;
        press(&mut a, Stroke::key("up"));
        assert!(!a.terminal_open);
        let dir = a.keyed.dir.clone();
        let mut b = super::super::tests::app();
        b.keyed = crate::state::KeyedStore { dir };
        let sid_b = super::super::tests::session(&mut b);
        assert_eq!(sid_b, sid);
        // Simulate a restart landing on Home, then opening the session.
        b.terminal_open_by_session.clear();
        b.route = crate::Route::Home;
        b.navigate(b.session_route(sid.clone()));
        assert!(!b.terminal_open, "a restart restores the closed dock");
        // Palette has exactly one visible "New terminal" (the slash form is hidden).
        let news = a.commands().into_iter().filter(|c| c.palette && c.title == "New terminal").count();
        assert_eq!(news, 1);
        // Placeholder failure after switching away: no toast, no selection clear.
        press(&mut a, Stroke::key("d"));
        let placeholder = leaves(&a, &sid).into_iter().find(|l| is_pending(l)).expect("placeholder");
        a.route = crate::Route::Home;
        a.toast = None;
        a.fail_terminal_placeholder(&sid, &placeholder, Some("pty_1"), None);
        assert!(a.toast.is_none(), "no toast over another session");
        assert_eq!(leaves(&a, &sid), ["pty_1"], "the placeholder was still removed");
    }

    #[test]
    fn layout_persists_per_session_and_restores_focus() {
        let (mut a, sid) = split_app(2);
        a.focus_terminal_leaf(&sid, "pty_2");
        // A fresh app over the same keyed store restores tree + focus for the session.
        let dir = a.keyed.dir.clone();
        let mut b = super::super::tests::app();
        b.keyed = crate::state::KeyedStore { dir };
        let sid_b = super::super::tests::session(&mut b);
        assert_eq!(sid_b, sid);
        b.terminal_lists.insert(sid.clone(), a.terminal_lists[&sid].clone());
        b.ensure_terminal_layout(&sid);
        assert_eq!(leaves(&b, &sid), ["pty_1", "pty_2"]);
        assert_eq!(b.terminal_layouts[&sid].focused_leaf().as_deref(), Some("pty_2"));
        // A stale persisted id is pruned once the real list is known.
        b.terminal_lists.insert(sid.clone(), vec![serde_json::json!({"id": "pty_1", "title": "Terminal 1", "sessionID": sid})]);
        b.prune_terminal_layout(&sid);
        assert_eq!(leaves(&b, &sid), ["pty_1"]);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn attaches_over_websocket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (got_tx, mut got_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut peek = [0u8; 512];
                let n = sock.peek(&mut peek).await.unwrap();
                let head = String::from_utf8_lossy(&peek[..n]).to_string();
                if head.contains("/connect?") {
                    let got_tx = got_tx.clone();
                    tokio::spawn(async move {
                        let ws = tokio_tungstenite::accept_async(sock).await.unwrap();
                        let (mut sink, mut stream) = ws.split();
                        let attached = r#"{"type":"attached","attachmentID":"a","inputProtocol":1,"info":{"size":{"cols":20,"rows":5}},"role":"controller","generation":1,"replay":{}}"#;
                        sink.send(WsMessage::Text(attached.into())).await.unwrap();
                        sink.send(WsMessage::Binary(b"hello world".to_vec().into())).await.unwrap();
                        sink.send(WsMessage::Text(r#"{"type":"replay_complete","endOffset":11}"#.into())).await.unwrap();
                        while let Some(Ok(WsMessage::Binary(b))) = stream.next().await {
                            let _ = got_tx.send(b.to_vec());
                        }
                    });
                    continue;
                }
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let body = if head.contains("/snapshot") {
                    r#"{"data":{"info":{"id":"pty_1","size":{"cols":20,"rows":5},"output":{"head":0,"tail":0}},"text":"","checkpoint":"","cursor":{"x":0,"y":0}}}"#
                } else {
                    r#"{"data":{"ticket":"t","expires_in":60}}"#
                };
                let resp = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let opts = super::super::TuiOptions { url: format!("http://{addr}"), directory: "/tmp".into(), ..Default::default() };
        let mut app = App::new(opts, crate::config::Config::from_value(serde_json::json!({})), tx);
        app.attach_terminal("pty_1");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if let Ok(Some(super::super::AppMsg::Apply(f))) = tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await {
                f(&mut app);
            }
            if app.terminal_states["pty_1"].restored {
                break;
            }
        }
        let st = app.terminal_states.get_mut("pty_1").unwrap();
        assert!(st.attached && st.restored && st.controller);
        assert!(st.parser.screen().contents().contains("hello world"));
        st.size = (20, 5);
        st.input(b"ls\r");
        let first = tokio::time::timeout(std::time::Duration::from_secs(3), got_rx.recv()).await.unwrap().unwrap();
        assert_eq!(first, interaction_frame(80, 24, None));
        let second = tokio::time::timeout(std::time::Duration::from_secs(3), got_rx.recv()).await.unwrap().unwrap();
        assert_eq!(second, interaction_frame(20, 5, Some(b"ls\r")));
    }
}
