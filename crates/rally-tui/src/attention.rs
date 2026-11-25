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

/// Play `path`, returning whether a player was actually started.
fn play(path: &str, volume: f64) -> bool {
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
            return true;
        }
    }
    false
}

/// The freedesktop sound theme's directory, present on most Linux desktops.
const FREEDESKTOP_SOUNDS: &str = "/usr/share/sounds/freedesktop/stereo";

/// A sound file to use for `kind` when `attention.sounds.<kind>` is not configured.
///
/// Falling back to the terminal bell alone is not enough: the bell is a compile-time option, and a
/// terminal built with it off (dwm's `st` defaults to `bellvolume = 0`) swallows the `BEL` byte
/// silently, so `attention.sound: true` produced no audible feedback at all. A themed `.oga` played
/// through `paplay`/`ffplay`/`aplay` works regardless of what the terminal thinks of `BEL`.
///
/// Only a file that exists is returned, so a machine without the theme still reaches the bell.
fn default_sound(kind: &str) -> Option<String> {
    let name = match kind {
        "error" => "dialog-error.oga",
        "permission" | "question" => "message.oga",
        _ => "complete.oga",
    };
    for candidate in [name, "bell.oga"] {
        let path = format!("{FREEDESKTOP_SOUNDS}/{candidate}");
        if std::path::Path::new(&path).is_file() {
            return Some(path);
        }
    }
    None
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
/// Suppression is checked in two places on purpose, and each has its own job. [`desktop`] consults
/// this itself so it can never spawn a notifier, whatever calls it. [`notify`] consults it *once*,
/// up front, and returns before either the popup or the sound channel runs — so the OSC fallback
/// (which writes to raw file descriptor 1, outside libtest's capture, leaking escape sequences and
/// real popups out of `cargo test`) and the sound player are both unreachable in a suppressed run.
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

/// Whether a notification should be raised at all — the single gate both the popup and the sound
/// obey.
///
/// A focused window is not a reason to stay silent: the user may be looking at a different chat
/// while this one finishes. Only a focused window *showing the session that just finished*
/// (`viewing`) could mean the user already sees the result, and `viewing_alerts` decides whether
/// even that suppresses the alert. It is `true` by default — a user who asked to be told when an
/// agent finishes should be told, including when they are sitting in that chat — and `false` only
/// when `attention.viewing` is `"silent"`.
///
/// Focus reporting is optional — it needs the terminal to send `CSI ?1004h` focus events, which
/// tmux only forwards with `focus-events on` and some emulators never send at all — so `focused`
/// stays `None` when we have not been told anything. `None` means "unknown", not "unfocused", and
/// still notifies.
///
/// `attention_on` means "**any** channel is switched on", not "desktop notifications are on".
/// [`deliver`] owns the per-channel choice; passing `attention.notifications` alone here would make
/// a user who wants only sound (`notifications: false, sound: true`) get neither. Only a subagent
/// session (`child`) or a fully disabled feature (`attention_on == false`) are silent regardless.
fn should_raise(focused: Option<bool>, viewing: bool, child: bool, attention_on: bool, viewing_alerts: bool) -> bool {
    attention_on && !child && (viewing_alerts || !(focused == Some(true) && viewing))
}

/// The two channels one attention decision drives: the desktop popup and the sound.
///
/// Both are downstream of the *same* `raise` boolean. The bug this replaces computed the popup's
/// gate and the sound's gate independently — the sound branch re-read the suppression predicate and
/// ignored the focus/viewing decision — so a focused window showing the finished chat muted the
/// popup while the sound still played: "sound but no popup". `notifications` and `sound` here only
/// choose which channels a *raised* alert uses; neither can turn a silent alert into a noisy one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Deliver {
    popup: bool,
    sound: bool,
}

fn deliver(raise: bool, notifications: bool, sound: bool) -> Deliver {
    Deliver { popup: raise && notifications, sound: raise && sound }
}

/// The one decision [`notify`] makes: whether to alert at all, and which channels a raised alert
/// uses.
///
/// This is the seam the tests drive, because it is pure — no notifier, no sound player, no
/// terminal. `notify` itself calls exactly this and nothing else decides what fires.
///
/// The single subtlety lives here: [`should_raise`] is fed `notifications || sound`, "any channel
/// is on", while [`deliver`] receives the two flags separately. Feeding `notifications` alone into
/// `should_raise` would silently silence a `{"notifications": false, "sound": true}` user's sound —
/// the two settings are independent, and "no popups" must never mean "no sound".
fn decide(
    focused: Option<bool>,
    viewing: bool,
    child: bool,
    notifications: bool,
    sound: bool,
    viewing_alerts: bool,
) -> Deliver {
    let attention_on = notifications || sound;
    let raise = should_raise(focused, viewing, child, attention_on, viewing_alerts);
    deliver(raise, notifications, sound)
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
    // A suppressed run must not reach the desktop *or* write the OSC fallback *or* play a sound. The
    // OSC fallback writes raw file descriptor 1, which libtest does not capture, so letting it run
    // would leak escape sequences out of `cargo test` — and an audible alert per fixture would leak
    // from any harness that links this crate. One check, once, before either channel can fire.
    if is_notification_delivery_suppressed() {
        return;
    }
    let notifications = app.config.notifications();
    let sound = app.config.sound();
    if !notifications && !sound {
        return;
    }
    let child = app.session().is_some_and(|s| s.parent_id.is_some());
    let viewing = session.is_some() && session == app.session_id();
    // The alert decision, made once, by `decide`: the popup and the sound both read its result, so
    // there is no path where one fires and the other does not.
    let channels = decide(app.focused, viewing, child, notifications, sound, app.config.viewing_alerts());
    if channels.popup && !desktop(title.unwrap_or("OpenCode"), message, kind) {
        let seq = notification_sequence(title.unwrap_or("OpenCode"), message);
        use std::io::Write;
        let _ = std::io::stdout().write_all(seq.as_bytes());
        let _ = std::io::stdout().flush();
    }
    if channels.sound {
        let path = app
            .config
            .get(&format!("attention.sounds.{kind}"))
            .or_else(|| app.config.get("attention.sounds.default"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| default_sound(kind));
        match path {
            Some(p) => {
                if !play(&p, app.config.volume()) {
                    // No usable player: fall through to the bell rather than staying silent.
                    use std::io::Write;
                    let _ = std::io::stdout().write_all(b"\x07");
                    let _ = std::io::stdout().flush();
                }
            }
            None => {
                // No themed file on this machine: the terminal bell is all that is left. A terminal
                // built with the bell off (dwm's `st` ships `bellvolume = 0`) stays silent, which is
                // why `default_sound` is tried first.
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
    /// the alert — and only when `attention.viewing` asks for that. Locked down: a focused window
    /// with another chat on screen still notifies.
    #[test]
    fn a_focused_window_still_notifies_for_another_chat() {
        // Arrange: the window is focused, but the chat that finished is not the one on screen.
        let focused = Some(true);
        let viewing_other = false;

        // Act: `viewing_alerts: false` is the strictest setting, and it still raises here.
        let raised = should_raise(focused, viewing_other, false, true, false);

        // Assert
        assert!(raised);
    }

    /// `attention.viewing: "silent"` is the opt-in version of the old behaviour: a focused window
    /// showing the chat that just finished stays quiet.
    #[test]
    fn viewing_can_be_configured_to_stay_silent() {
        // Arrange: the user is looking at the session that just finished, and asked for silence.
        let focused = Some(true);
        let viewing = true;

        // Act
        let raised = should_raise(focused, viewing, false, true, false);

        // Assert
        assert!(!raised, "\"silent\" must keep the focused-and-viewing case quiet");
    }

    /// The user asked twice to be told when an agent finishes, so being in that chat is not a reason
    /// to withhold the alert. This is the default (`attention.viewing: "notify"`).
    #[test]
    fn a_finished_chat_notifies_even_while_viewing_by_default() {
        // Arrange: the window is focused *and* showing the session that just finished.
        let focused = Some(true);
        let viewing = true;

        // Act: `viewing_alerts: true` is the default.
        let raised = should_raise(focused, viewing, false, true, true);

        // Assert
        assert!(raised, "the default must alert even while viewing the finished chat");
    }

    /// The bug this whole change fixes: the popup and the sound were gated by different predicates,
    /// so a focused window showing the finished chat produced "sound but no popup". Both channels
    /// now derive from one `raise` value, and no combination can make them disagree.
    ///
    /// The invariant, swept over every input *and* all four channel-flag combinations:
    /// `popup == raise && notifications` and `sound == raise && sound`.
    #[test]
    fn the_popup_and_the_sound_share_one_decision() {
        // Arrange: every combination of the inputs that feed the gate, and both channel flags.
        let focuses = [Some(true), Some(false), None];
        let viewings = [true, false];
        let children = [true, false];
        let notifications_flags = [true, false];
        let sound_flags = [true, false];
        let viewing_alerts = [true, false];

        for focused in focuses {
            for viewing in viewings {
                for child in children {
                    for notifications in notifications_flags {
                        for sound in sound_flags {
                            for viewing_alerts in viewing_alerts {
                                // Act: one decision, then both channels.
                                let raise = should_raise(focused, viewing, child, notifications || sound, viewing_alerts);
                                let channels = deliver(raise, notifications, sound);
                                let ctx = format!(
                                    "{focused:?}/{viewing}/{child}/notif={notifications}/sound={sound}/{viewing_alerts}"
                                );

                                // Assert: each channel follows the one decision, filtered by its own flag.
                                assert_eq!(
                                    channels.popup,
                                    raise && notifications,
                                    "popup diverged from `raise && notifications` for {ctx}"
                                );
                                assert_eq!(
                                    channels.sound,
                                    raise && sound,
                                    "sound diverged from `raise && sound` for {ctx}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// A channel switched off stays off while the *other* one still fires — the settings are
    /// independent, so "no popups" must never mean "no sound" and vice versa.
    #[test]
    fn a_disabled_channel_does_not_enable_the_other() {
        // Arrange: the alert is raised; only one channel is on in each case.

        // Act
        let sound_only = deliver(true, false, true);
        let popup_only = deliver(true, true, false);
        let withheld = deliver(false, true, true);

        // Assert: the enabled channel fires and the disabled one does not.
        assert_eq!(sound_only, Deliver { popup: false, sound: true }, "a sound-only user must hear it");
        assert_eq!(popup_only, Deliver { popup: true, sound: false }, "a popup-only user must see it");
        assert_eq!(withheld, Deliver { popup: false, sound: false }, "a withheld alert fires nothing");
    }

    /// The regression this pins: the unified gate was fed `notifications` alone, so
    /// `{"attention": {"notifications": false, "sound": true}}` — a legitimate "sound but no popups"
    /// configuration — produced neither channel. `enabled` must mean "any channel is on", and the
    /// per-channel choice must stay in `deliver`.
    ///
    /// This drives `decide`, which is exactly what `notify` calls, so a future edit to the gate
    /// cannot reintroduce the bug behind a passing `deliver`-only test.
    #[test]
    fn sound_only_configuration_still_plays_with_notifications_off() {
        // Arrange: notifications off, sound on, and the alert would otherwise be raised.
        let notifications = false;
        let sound = true;

        // Act
        let channels = decide(Some(false), false, false, notifications, sound, true);

        // Assert: no popup (as asked), but the sound still plays.
        assert!(!channels.popup, "notifications: false must not raise a popup");
        assert!(channels.sound, "notifications: false must not silence the sound");
    }

    #[test]
    fn an_unfocused_window_notifies_even_while_viewing() {
        // Arrange: the terminal reported a loss of focus for the session on screen.
        let focused = Some(false);

        // Act: the strict setting must not suppress this — the user is elsewhere.
        let raised = should_raise(focused, true, false, true, false);

        // Assert: `Some(false)` is a known focus loss, so the user is elsewhere.
        assert!(raised);
    }

    #[test]
    fn unknown_focus_notifies_even_while_viewing() {
        // Arrange: this terminal never sent a focus event, so `None` means "unknown", not "unfocused".
        let focused = None;

        // Act
        let raised = should_raise(focused, true, false, true, false);

        // Assert
        assert!(raised);
    }

    #[test]
    fn a_child_session_never_raises_an_alert() {
        // Arrange: a subagent finished while the window is focused on an unrelated chat.
        let child = true;

        // Act / Assert: no focus, viewing or config combination brings a child back.
        assert!(!should_raise(Some(true), false, child, true, true));
        assert!(!should_raise(Some(false), false, child, true, true));
        assert!(!should_raise(None, true, child, true, true));
        assert!(!should_raise(Some(true), true, child, true, false));
    }

    #[test]
    fn no_channel_enabled_never_raises() {
        // Arrange: both `attention.notifications` and `attention.sound` are off, so the feature is
        // entirely disabled (`attention_on` is false).
        let attention_on = false;

        // Act / Assert
        assert!(!should_raise(Some(false), false, false, attention_on, true));
        assert!(!should_raise(None, true, false, attention_on, true));
        assert!(!should_raise(Some(true), true, false, attention_on, false));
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

    /// The regression this pins: `attention.sound: true` with no `attention.sounds.*` configured
    /// wrote a bare `BEL` byte and nothing else. On a terminal built with the bell off (dwm's `st`
    /// ships `bellvolume = 0`) that is inaudible, so the setting looked broken.
    ///
    /// The fix is that an unconfigured kind resolves to a real themed file. What is asserted here is
    /// the mapping, not the file's presence: `default_sound` is allowed to return `None` on a box
    /// without the sound theme (the bell is then the only option), so the test skips rather than
    /// fails there — and it must never return a path that does not exist.
    #[test]
    fn an_unconfigured_kind_resolves_to_a_real_sound_file_when_the_theme_exists() {
        // Arrange: the desktop theme directory, which is what `default_sound` reads.
        if !std::path::Path::new(super::FREEDESKTOP_SOUNDS).is_dir() {
            // No theme on this machine: `default_sound` correctly falls back to the bell.
            assert_eq!(default_sound("done"), None, "with no theme there must be no invented path");
            return;
        }

        // Act: resolve the alert kinds the event path actually raises.
        for kind in ["done", "error", "permission", "question", "subagent_done", "default"] {
            let resolved = default_sound(kind);

            // Assert: a path is offered and it is a file that exists, so `play` can open it.
            let path = resolved.unwrap_or_else(|| panic!("no sound resolved for kind {kind:?}"));
            assert!(
                std::path::Path::new(&path).is_file(),
                "resolved sound for {kind:?} must exist on disk, got {path}"
            );
        }
    }

    /// An error should not sound like a completion. The kinds are separated so a failure is audible
    /// as a failure, which is the only reason to carry more than one file name here.
    #[test]
    fn an_error_uses_a_different_sound_from_a_completion() {
        // Arrange: skip when the theme is absent, where both resolve to `None` by design.
        if !std::path::Path::new(super::FREEDESKTOP_SOUNDS).is_dir() {
            return;
        }

        // Act
        let error = default_sound("error");
        let done = default_sound("done");

        // Assert: distinct files, both real.
        assert_ne!(error, done, "an error and a completion must not share a sound");
    }
}
