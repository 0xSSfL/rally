//! Display-only escaping for approval surfaces (permission dock/form).
//!
//! A command, path or pattern the agent asks to approve is untrusted
//! text: it can carry terminal escapes (erase line, move cursor),
//! C0/C1 controls, bidi overrides/isolates that visually reorder the
//! string, and zero-width/BOM characters that make two different
//! strings look identical. Written to the terminal raw, what the
//! user reads is not what they approve. This renders those
//! characters as visible notation (`\x1b`, `\t`, `\n`, `\u{202E}`).
//!
//! Display only: the approved/executed request is never rewritten.
//! Ordinary text — including Arabic and emoji — passes through
//! unchanged. Mirrors `lib/displayEscape.ts` in the desktop GUI.

fn notation(code: u32) -> String {
    match code {
        0x09 => "\\t".into(),
        0x0a => "\\n".into(),
        0x0d => "\\r".into(),
        _ if code <= 0xff => format!("\\x{code:02x}"),
        _ => format!("\\u{{{code:04X}}}"),
    }
}

fn is_unsafe(code: u32) -> bool {
    code <= 0x1f // C0 controls (incl. ESC, tab, newline, CR)
        || (0x7f..=0x9f).contains(&code) // DEL + C1 controls
        || code == 0x00ad // soft hyphen (invisible unless it breaks)
        || code == 0x034f // combining grapheme joiner
        || code == 0x061c // Arabic letter mark
        || code == 0x180e // Mongolian vowel separator (was zero-width)
        // Zero-width space + LRM/RLM. U+200C ZWNJ and U+200D ZWJ are
        // deliberately exempt: they are legitimate, meaning-bearing
        // characters in Arabic-script text (e.g. Persian) and in
        // emoji sequences, so escaping them would corrupt honest text.
        || code == 0x200b
        || (0x200e..=0x200f).contains(&code)
        || code == 0x2028 // line separator
        || code == 0x2029 // paragraph separator
        || (0x202a..=0x202e).contains(&code) // bidi embeddings/overrides
        || code == 0x2060 // word joiner
        || (0x2061..=0x2064).contains(&code) // invisible operators
        || matches!(code, 0x115f | 0x1160 | 0x3164 | 0xffa0) // Hangul fillers
        || (0x180b..=0x180d).contains(&code) // Mongolian free variation selectors
        || (0xe0100..=0xe01ef).contains(&code) // supplementary variation selectors
        || (0x2066..=0x2069).contains(&code) // bidi isolates
        || (0x206a..=0x206f).contains(&code) // deprecated format controls
        // Variation selectors U+FE00–U+FE0F are deliberately left
        // alone: they select legitimate emoji/text presentation.
        || code == 0xfeff // BOM / zero-width no-break space
        || (0xfff9..=0xfffb).contains(&code) // interlinear annotation anchors
        || code == 0xe0001 // language tag
        || (0xe0020..=0xe007f).contains(&code) // tag characters (invisible payload)
}

/// Escape control/invisible characters as visible notation.
pub fn escape_display_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for char in text.chars() {
        let code = char as u32;
        if is_unsafe(code) {
            out.push_str(&notation(code));
        } else {
            out.push(char);
        }
    }
    out
}

/// Escape a multi-line block (a diff/patch body) for display: same
/// notation as [`escape_display_text`], but newlines and tabs are
/// structural there — line breaks separate diff lines and tabs are
/// ordinary code indentation — so they pass through, and CRLF line
/// endings are shown as plain newlines. A lone CR is still escaped.
pub fn escape_display_block(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        match char {
            '\n' | '\t' => out.push(char),
            '\r' if chars.peek() == Some(&'\n') => {}
            _ => {
                let code = char as u32;
                if is_unsafe(code) {
                    out.push_str(&notation(code));
                } else {
                    out.push(char);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_terminal_and_controls() {
        assert_eq!(escape_display_text("rm x \u{1b}[2K\u{1b}[1A safe"), "rm x \\x1b[2K\\x1b[1A safe");
        assert_eq!(escape_display_text("a\tb\nc\rd"), "a\\tb\\nc\\rd");
        assert_eq!(escape_display_text("bell\u{7} nel\u{85} del\u{7f}"), "bell\\x07 nel\\x85 del\\x7f");
    }

    #[test]
    fn escapes_bidi_and_zero_width() {
        assert_eq!(escape_display_text("echo ok\u{202e}gnp.exe\u{202c}"), "echo ok\\u{202E}gnp.exe\\u{202C}");
        assert_eq!(escape_display_text("https://x/\u{2066}evil\u{2069}"), "https://x/\\u{2066}evil\\u{2069}");
        assert_eq!(escape_display_text("report\u{200b}.txt\u{feff}"), "report\\u{200B}.txt\\u{FEFF}");
    }

    #[test]
    fn benign_text_unchanged() {
        for text in ["git status --short", "echo مرحبا بالعالم", "echo 🚀 done", ""] {
            assert_eq!(escape_display_text(text), text);
        }
    }

    #[test]
    fn zwnj_and_zwj_are_legitimate_and_unchanged() {
        // Persian word with U+200C ZWNJ, woman-technologist emoji with U+200D ZWJ.
        for text in ["echo می\u{200c}خواهم", "echo 👩\u{200d}💻 done"] {
            assert_eq!(escape_display_text(text), text);
        }
        // Their neighbours still escape: ZWSP, LRM, RLM.
        assert_eq!(escape_display_text("a\u{200b}b\u{200e}c\u{200f}d"), "a\\u{200B}b\\u{200E}c\\u{200F}d");
    }

    #[test]
    fn escapes_tag_and_other_invisible_format_chars() {
        assert_eq!(
            escape_display_text("x\u{e0001}\u{e0061}\u{e007f}y"),
            "x\\u{E0001}\\u{E0061}\\u{E007F}y"
        );
        assert_eq!(
            escape_display_text("a\u{ad}b\u{34f}c\u{180e}d\u{206a}e\u{206f}f\u{fff9}g\u{fffb}h"),
            "a\\xadb\\u{034F}c\\u{180E}d\\u{206A}e\\u{206F}f\\u{FFF9}g\\u{FFFB}h"
        );
        // Variation selector (emoji presentation) is left alone.
        assert_eq!(escape_display_text("echo ❤️"), "echo ❤️");
    }

    #[test]
    fn block_keeps_structure_escapes_the_rest() {
        let diff = "--- a/x\u{1b}[2K\r\n+++ b/x\n@@ -1 +1 @@\n-\told\u{202e}\n+new\u{200b}\n";
        assert_eq!(
            escape_display_block(diff),
            "--- a/x\\x1b[2K\n+++ b/x\n@@ -1 +1 @@\n-\told\\u{202E}\n+new\\u{200B}\n"
        );
        // Lone CR is not structural.
        assert_eq!(escape_display_block("a\rb"), "a\\rb");
        assert_eq!(escape_display_block("plain\n\tcode\n"), "plain\n\tcode\n");
    }
}
