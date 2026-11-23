//! Attention: desktop notifications (terminal escape sequences) and sounds (spec §7.7).

use crate::app::App;

fn normalize(s: &str, max: usize) -> String {
    let s = crate::util::locale::strip_ansi(s);
    let s: String = s.replace(['\n', '\r'], " ").chars().filter(|c| !c.is_control()).collect();
    crate::util::locale::truncate(&s, max)
}

/// Notification escape: OSC 777 (rxvt/foot/ghostty/WezTerm) plus OSC 9 (iTerm2/kitty).
pub fn notification_sequence(title: &str, message: &str) -> String {
    let title = normalize(title, 80);
    let message = normalize(message, 240);
    format!("\x1b]777;notify;{title};{message}\x07\x1b]9;{message}\x07")
}

fn play(path: &str, volume: f64) {
    let vol = volume.clamp(0.0, 1.0);
    let candidates: Vec<(&str, Vec<String>)> = if cfg!(target_os = "macos") {
        vec![("afplay", vec!["-v".into(), format!("{vol}"), path.into()])]
    } else {
        vec![
            ("paplay", vec![format!("--volume={}", (vol * 65536.0) as u32), path.into()]),
            ("ffplay", vec!["-nodisp".into(), "-autoexit".into(), "-loglevel".into(), "quiet".into(), "-volume".into(), format!("{}", (vol * 100.0) as u32), path.into()]),
            ("aplay", vec!["-q".into(), path.into()]),
        ]
    };
    for (cmd, args) in candidates {
        if std::process::Command::new(cmd)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            return;
        }
    }
}

/// Whether a desktop notification should be raised.
///
/// Focus reporting is not universal: it needs the terminal to send `CSI ?1004h` focus events, which
/// tmux only forwards with `focus-events on` and some emulators never send at all. So `focused`
/// stays `None` when we have not been told anything, and `None` means "unknown", not "unfocused" —
/// we notify unless the terminal is *known* to be focused. Only a subagent session (`child`) is
/// silent even then.
fn should_raise(focused: Option<bool>, child: bool, enabled: bool) -> bool {
    enabled && !child && focused != Some(true)
}

/// Raise attention for `kind` (`default|question|permission|error|done|subagent_done`).
pub fn notify(app: &mut App, kind: &str, message: &str, title: Option<&str>) {
    // The `opencode.notifications` built-in, unless disabled in /plugins.
    if !app.builtin_active("opencode.notifications") {
        return;
    }
    let notifications = app.config.notifications();
    let sound = app.config.sound();
    if !notifications && !sound {
        return;
    }
    let child = app.session().is_some_and(|s| s.parent_id.is_some());
    if should_raise(app.focused, child, notifications) {
        let seq = notification_sequence(title.unwrap_or("OpenCode"), message);
        use std::io::Write;
        let _ = std::io::stdout().write_all(seq.as_bytes());
        let _ = std::io::stdout().flush();
    }
    if sound {
        let path = app
            .config
            .get(&format!("attention.sounds.{kind}"))
            .or_else(|| app.config.get("attention.sounds.default"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        match path {
            Some(p) => play(&p, app.config.volume()),
            None => {
                // Built-in sound packs ship as mp3 assets upstream; fall back to the terminal bell.
                use std::io::Write;
                let _ = std::io::stdout().write_all(b"\x07");
                let _ = std::io::stdout().flush();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence() {
        let s = super::notification_sequence("Title", "line\nbreak \x1b[31mred\x1b[0m");
        assert_eq!(s, "\x1b]777;notify;Title;line break red\x07\x1b]9;line break red\x07");
    }

    /// Focus reporting is optional in terminals, so only a *known* focus suppresses the alert.
    #[test]
    fn focus_decides_the_alert() {
        // Known unfocused and unknown focus both raise: `None` is "unknown", not "unfocused".
        assert!(should_raise(Some(false), false, true));
        assert!(should_raise(None, false, true));
        // Known focused means the user is already looking at it.
        assert!(!should_raise(Some(true), false, true));
        // A subagent session never raises a desktop notification.
        assert!(!should_raise(None, true, true));
        assert!(!should_raise(Some(false), true, true));
        // Disabled notifications never raise, whatever the focus.
        assert!(!should_raise(None, false, false));
        assert!(!should_raise(Some(false), false, false));
    }
}
