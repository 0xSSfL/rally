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

/// Environment variable that silences every attention notification when set to a non-empty value.
///
/// This is both a user-facing opt-out and the guard that keeps a test harness which *links* this
/// crate (and so is not compiled with `cfg(test)`) from reaching a real notifier.
const NO_DESKTOP_NOTIFY_ENV: &str = "RALLY_NO_DESKTOP_NOTIFY";

/// Whether a value for [`NO_DESKTOP_NOTIFY_ENV`] means "stay silent".
///
/// Anything non-empty opts out; an empty value (or an unset variable) does not, so
/// `RALLY_NO_DESKTOP_NOTIFY= rally` behaves like the variable being absent.
fn is_opt_out_value(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_some_and(|v| !v.is_empty())
}

/// Whether notification delivery must be suppressed for the current process.
///
/// Suppression is checked in two places on purpose. [`desktop`] consults this itself so it can
/// never spawn a notifier, and [`notify`] consults it before the OSC fallback so a suppressed run
/// raises no notification at all. The OSC fallback writes to raw file descriptor 1, which the
/// libtest capture mechanism does not intercept, so letting it run would leak escape sequences —
/// and, in a terminal that understands OSC 777/9, real popups — out of `cargo test`.
fn is_notification_delivery_suppressed() -> bool {
    if cfg!(test) {
        return true;
    }
    is_opt_out_value(std::env::var_os(NO_DESKTOP_NOTIFY_ENV).as_deref())
}

/// Launch a real desktop notifier, returning whether one was started.
///
/// The OSC sequences in [`notification_sequence`] cover rxvt, foot, ghostty, WezTerm, iTerm2 and
/// kitty, but not `st` or a bare xterm, which drop them silently. On Linux a real D-Bus
/// notification through `notify-send` is therefore tried first, and OSC stays the fallback for
/// terminals that have no notifier binary. The caller skips OSC when this reports success, so a
/// terminal that supports both does not ring twice. macOS has no `notify-send`, so it keeps the
/// OSC path.
///
/// This never spawns from a test run. Two guards apply, cheapest first:
///
/// 1. `cfg!(test)` — anything compiled into this crate's own test harness reports "no notifier".
/// 2. [`NO_DESKTOP_NOTIFY_ENV`] — read at call time, so integration tests and any harness that
///    links the crate rather than building it with `cfg(test)` are also silent.
///
/// The guards exist because the test suite drives the production event path: fuzz fixtures such as
/// the markdown payload in `app/fuzz_tests.rs` and the synthetic `provider down` event in
/// `app/tcache_tests.rs` reach this function through `App::on_sse`, so an always-on transport turns
/// test fixtures into real notifications on the developer's desktop.
fn desktop(title: &str, message: &str, kind: &str) -> bool {
    if cfg!(test) {
        return false;
    }
    if is_opt_out_value(std::env::var_os(NO_DESKTOP_NOTIFY_ENV).as_deref()) {
        return false;
    }
    if cfg!(target_os = "macos") {
        return false;
    }
    let urgency = if kind == "error" { "critical" } else { "normal" };
    std::process::Command::new("notify-send")
        .args(["-a", "rally", "-u", urgency, title, message])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

/// Whether a desktop notification should be raised.
///
/// A focused window is not a reason to stay silent: the user may be looking at a different chat
/// while this one finishes. Only a focused window *showing the session that just finished*
/// (`viewing`) means the user already sees the result. Focus reporting is also optional — it needs
/// the terminal to send `CSI ?1004h` focus events, which tmux only forwards with `focus-events on`
/// and some emulators never send at all — so `focused` stays `None` when we have not been told
/// anything, and `None` means "unknown", not "unfocused", which notifies. Only a subagent session
/// (`child`) is silent regardless.
fn should_raise(focused: Option<bool>, viewing: bool, child: bool, enabled: bool) -> bool {
    enabled && !child && !(focused == Some(true) && viewing)
}

/// Raise attention for `kind` (`default|question|permission|error|done|subagent_done`).
///
/// `session` is the session the event belongs to; it is compared with the session on screen so a
/// focused window showing another chat still notifies. `None` means "cannot tell", which notifies.
pub fn notify(app: &mut App, kind: &str, message: &str, session: Option<&str>, title: Option<&str>) {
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
    let viewing = session.is_some() && session == app.session_id();
    // A suppressed run must not reach the desktop *or* write the OSC fallback. The fallback writes
    // raw file descriptor 1, which libtest does not capture, so falling through would leak escape
    // sequences out of `cargo test` — the very symptom this suppression exists to remove.
    let deliver = !is_notification_delivery_suppressed() && should_raise(app.focused, viewing, child, notifications);
    if deliver && !desktop(title.unwrap_or("OpenCode"), message, kind) {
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

    /// Focus reporting is optional in terminals, so only a *known* focus on this session suppresses
    /// the alert. Locked down: a focused window with another chat on screen still notifies.
    #[test]
    fn a_focused_window_still_notifies_for_another_chat() {
        // Arrange: the window is focused, but the chat that finished is not the one on screen.
        let focused = Some(true);
        let viewing_other = false;

        // Act
        let raised = should_raise(focused, viewing_other, false, true);

        // Assert
        assert!(raised);
    }

    #[test]
    fn a_focused_window_showing_the_finished_chat_stays_silent() {
        // Arrange: the user is already looking at the session that just finished.
        let focused = Some(true);
        let viewing = true;

        // Act
        let raised = should_raise(focused, viewing, false, true);

        // Assert
        assert!(!raised);
    }

    #[test]
    fn an_unfocused_window_notifies_even_while_viewing() {
        // Arrange: the terminal reported a loss of focus for the session on screen.
        let focused = Some(false);

        // Act
        let raised = should_raise(focused, true, false, true);

        // Assert: `Some(false)` is a known focus loss, so the user is elsewhere.
        assert!(raised);
    }

    #[test]
    fn unknown_focus_notifies_even_while_viewing() {
        // Arrange: this terminal never sent a focus event, so `None` means "unknown", not "unfocused".
        let focused = None;

        // Act
        let raised = should_raise(focused, true, false, true);

        // Assert
        assert!(raised);
    }

    #[test]
    fn a_child_session_never_raises_an_alert() {
        // Arrange: a subagent finished while the window is focused on an unrelated chat.
        let child = true;

        // Act / Assert: no focus or viewing combination brings a child back.
        assert!(!should_raise(Some(true), false, child, true));
        assert!(!should_raise(Some(false), false, child, true));
        assert!(!should_raise(None, true, child, true));
    }

    #[test]
    fn disabled_notifications_never_raise() {
        // Arrange: `opencode.notifications` was switched off in /plugins.
        let enabled = false;

        // Act / Assert
        assert!(!should_raise(Some(false), false, false, enabled));
        assert!(!should_raise(None, true, false, enabled));
    }

    /// Regression test for real desktop popups leaking out of `cargo test`.
    ///
    /// Broken state this pins down: `desktop` spawned `notify-send` unconditionally, so on a Linux
    /// box with `notify-send` installed it returned `true` from inside the test harness, and the
    /// suite's fuzz fixtures became real notifications on the developer's desktop.
    #[test]
    fn desktop_notifications_are_always_suppressed_in_tests() {
        // Arrange: the test harness is the thing that must never start a notifier.
        // (No extra setup: `cfg!(test)` is true for this whole module by construction.)

        // Act: ask for a notification exactly the way the production event path does.
        let started = desktop("t", "m", "done");

        // Assert: nothing was spawned, whatever `notify-send` exists on this machine.
        assert!(!started, "desktop() must not spawn a notifier from the test harness");
    }

    /// The opt-out predicate is what makes an *external* harness silent. It is tested here on its
    /// own because the environment variable cannot be exercised through `desktop()` from this
    /// module: `desktop` checks `cfg!(test)` first, so its env guard is unreachable here by design
    /// and a `desktop()`-based assertion would pass for the wrong reason.
    ///
    /// The `RALLY_NO_DESKTOP_NOTIFY=1` round trip through `desktop()` is deliberately not written:
    /// this crate is edition 2024, where `std::env::set_var` and `remove_var` are `unsafe`, and
    /// mutating the process environment races with every other thread in the harness. Silencing a
    /// guard is not worth unsound test code, so only the pure predicate is covered.
    #[test]
    fn a_non_empty_opt_out_value_suppresses_notifications() {
        use std::ffi::OsStr;

        // Arrange: the three shapes a caller can present — unset, empty, and a real value.
        let unset: Option<&OsStr> = None;
        let empty = Some(OsStr::new(""));
        let enabled = Some(OsStr::new("1"));

        // Act
        let suppressed_unset = is_opt_out_value(unset);
        let suppressed_empty = is_opt_out_value(empty);
        let suppressed_enabled = is_opt_out_value(enabled);
        // Assert: only a non-empty value opts out, so `RALLY_NO_DESKTOP_NOTIFY=` behaves like unset.
        assert!(!suppressed_unset, "an unset variable must not suppress notifications");
        assert!(!suppressed_empty, "an empty variable must not suppress notifications");
        assert!(suppressed_enabled, "a non-empty variable must suppress notifications");
    }
}
