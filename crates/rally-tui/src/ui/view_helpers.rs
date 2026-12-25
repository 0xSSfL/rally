//! Logo data, logo rendering and the exit epilogue (`src/util/presentation.ts`).

use super::text::{SLine, Seg};
use crate::theme::{Theme, tint};
use ratatui::style::{Modifier, Style};

/// Rally's block wordmark, four rows spelling `rally`. Every row is exactly [`LOGO_WIDTH`] display columns
/// (block glyphs are single-width), so the rows line up without padding — a guard test enforces it, because a
/// short row silently shifts the whole mark.
pub const LOGO: [&str; 4] = [
    "█▀▀▄ ▄▀▀▄ █    █    █  █",
    "█▀▀█ █  █ █    █    █  █",
    "█  ▀ █▀▀█ █    █    ▀▄▄▀",
    "▀    ▀  ▀ ▀    ▀     ▀▀ ",
];
/// Display columns of the wordmark, and the width a terminal needs to show it.
pub const LOGO_WIDTH: usize = 24;
/// Column where the wordmark's two tones meet: columns `0..10` are `r` and `a` (muted), `10..24` are `lly`
/// (base, bold). Column 9 is the space between `a` and the first `l`, so it belongs to the muted half and the
/// base half starts on a glyph. Splitting on one shared column index — rather than storing two hand-written
/// halves — is what keeps the halves aligned if a row is ever edited.
pub const LOGO_SPLIT: usize = 10;

/// `ra` (muted) / `lly` (base) halves of a wordmark row, split at [`LOGO_SPLIT`].
fn split_logo_row(row: &str) -> (String, String) {
    // Chars, not bytes: the block glyphs are multi-byte, so a byte index would split a glyph.
    let cut = row.char_indices().nth(LOGO_SPLIT).map_or(row.len(), |(i, _)| i);
    (row[..cut].to_string(), row[cut..].to_string())
}

/// The tiny `GO` mark, drawn by the Go upsell art (`ui/go_art.rs`).
pub const GO_LEFT: [&str; 4] = ["    ", "█▀▀▀", "█_^█", "▀▀▀▀"];
pub const GO_RIGHT: [&str; 4] = ["    ", "█▀▀█", "█__█", "▀▀▀▀"];

pub fn logo_line(text: &str, t: &Theme, fg: crate::theme::Rgba, bold: bool) -> Vec<Seg> {
    let shadow = tint(t.background.base, fg, 0.25);
    let mut base = Style::default().fg(fg.tui());
    if bold {
        base = base.add_modifier(Modifier::BOLD);
    }
    text.chars()
        .map(|c| match c {
            // Markers, not letters: `_` paints a shadow-background cell, which is how the GO art and the
            // epilogue draw their shading. The wordmark uses real glyphs only — a `_` there would show up as a
            // grey block instead of part of a letter.
            '_' => Seg::new(" ", base.bg(shadow.tui())),
            '^' => Seg::new("▀", base.bg(shadow.tui())),
            '~' => Seg::new("▀", Style::default().fg(shadow.tui())),
            ',' => Seg::new("▄", Style::default().fg(shadow.tui())),
            other => Seg::new(other.to_string(), base),
        })
        .collect()
}

/// Logo lines for the terminal size (`src/component/logo.tsx` breakpoints).
pub fn logo(t: &Theme, w: u16, h: u16) -> Vec<SLine> {
    // No room for a mark between the prompt and the edges.
    if h < 12 {
        return vec![];
    }
    // Narrower than the wordmark: one text line is legible where the block art would be clipped or stacked.
    if (w as usize) < LOGO_WIDTH {
        // Below the width of the word itself there is nothing honest to draw.
        if (w as usize) < "rally".len() {
            return vec![];
        }
        return vec![SLine::new(logo_line("rally", t, t.text.base, true))];
    }
    LOGO.iter()
        .map(|row| {
            let (left, right) = split_logo_row(row);
            let mut segs = logo_line(&left, t, t.text.muted, false);
            segs.extend(logo_line(&right, t, t.text.base, true));
            SLine::new(segs)
        })
        .collect()
}

fn ansi_logo_half(line: &str, fg: &str, shadow: &str, bg: &str) -> String {
    let reset = "\x1b[0m";
    let mut out = String::new();
    for c in line.chars() {
        match c {
            '_' => out.push_str(&format!("{bg} {reset}")),
            '^' => out.push_str(&format!("{fg}{bg}▀{reset}")),
            '~' => out.push_str(&format!("{shadow}▀{reset}")),
            ',' => out.push_str(&format!("{shadow}▄{reset}")),
            ' ' => out.push(' '),
            other => out.push_str(&format!("{fg}{other}{reset}")),
        }
    }
    out
}

/// `sessionEpilogue({title, sessionID})`.
pub fn session_epilogue(title: &str, session_id: &str) -> String {
    epilogue(Some((title, session_id)), None)
}

/// `epilogue({session, updatedVersion})`: the wordmark, "Run rally to use <version>" after an install, then the
/// session and how to continue it.
pub fn epilogue(session: Option<(&str, &str)>, updated_version: Option<&str>) -> String {
    let reset = "\x1b[0m";
    let bold = "\x1b[1m";
    let dim = "\x1b[90m";
    let mut lines = Vec::new();
    for row in LOGO {
        // Same art and same split as the home screen, so the exit message shows the same wordmark.
        let (left, right) = split_logo_row(row);
        let left = ansi_logo_half(&left, "\x1b[90m", "\x1b[38;5;235m", "\x1b[48;5;235m");
        let right = ansi_logo_half(&right, reset, "\x1b[38;5;238m", "\x1b[48;5;238m");
        lines.push(format!("  {left}{right}"));
    }
    lines.push(String::new());
    if let Some(v) = updated_version {
        lines.push(format!("  {dim}Run {reset}{bold}rally{reset}{dim} to use {reset}{bold}{v}{reset}"));
        lines.push(String::new());
    }
    if let Some((title, session_id)) = session {
        lines.push(format!("  {dim}{:<10}{reset}{bold}{title}{reset}", "Session"));
        lines.push(format!("  {dim}{:<10}{reset}{bold}rally -s {session_id}{reset}", "Continue"));
        lines.push(String::new());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn epilogue_format() {
        let e = super::session_epilogue("Fix bug", "ses_1");
        assert!(e.contains("\x1b[90mSession   \x1b[0m\x1b[1mFix bug\x1b[0m"));
        assert!(e.contains("Continue  \x1b[0m\x1b[1mrally -s ses_1"));
        assert_eq!(e.lines().count(), 7);
    }
}
