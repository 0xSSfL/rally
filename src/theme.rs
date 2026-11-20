//! Theme colors: follow the terminal's pywal palette when available.
//!
//! pywal writes `~/.cache/wal/colors` as 16 `#RRGGBB` lines. rally reads it
//! once on startup and maps the base ANSI slots to UI roles. With no pywal
//! file, ANSI colors are used so the TUI still follows the terminal theme.

use std::sync::OnceLock;

use ratatui::style::Color;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub accent: Color,
    pub text: Color,
    pub muted: Color,
    pub green: Color,
    pub yellow: Color,
    pub red: Color,
    pub panel: Color,
}

static PALETTE: OnceLock<Palette> = OnceLock::new();

/// The active palette (pywal-backed, or ANSI fallback).
pub fn palette() -> &'static Palette {
    PALETTE.get_or_init(load)
}

fn load() -> Palette {
    let colors = dirs::home_dir()
        .map(|h| h.join(".cache").join("wal").join("colors"))
        .and_then(|p| std::fs::read_to_string(p).ok());
    if let Some(text) = colors {
        let lines: Vec<&str> = text.lines().take(16).collect();
        if lines.len() >= 8 {
            return Palette {
                accent: ansi(&lines, 4),
                text: ansi(&lines, 7),
                muted: ansi(&lines, 8),
                green: ansi(&lines, 2),
                yellow: ansi(&lines, 3),
                red: ansi(&lines, 1),
                panel: ansi(&lines, 0),
            };
        }
    }
    Palette {
        accent: Color::Cyan,
        text: Color::Reset,
        muted: Color::DarkGray,
        green: Color::Green,
        yellow: Color::Yellow,
        red: Color::Red,
        panel: Color::Reset,
    }
}

fn ansi(lines: &[&str], index: usize) -> Color {
    lines
        .get(index)
        .and_then(|line| parse_hex(line.trim()))
        .unwrap_or(Color::Reset)
}

fn parse_hex(s: &str) -> Option<Color> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(Color::Rgb(r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pywal_hex_colors() {
        assert_eq!(parse_hex("#1c160c"), Some(Color::Rgb(28, 22, 12)));
        assert_eq!(parse_hex("not a color"), None);
        assert_eq!(parse_hex("#fff"), None);
    }
}
