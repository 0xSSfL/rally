# Phase 49 — a finished agent notifies, and an unconfigured kind plays a real sound (fix/notify-finish)

**Done.** Three reports, all real, all in `crates/rally-tui/src/attention.rs`.

- **A notification was suppressed whenever the window had focus.** `should_raise` was
  `enabled && !child && focused != Some(true)` — so a focused terminal silenced *every* alert, even
  one for a chat the user was not looking at. This is why "the agent finished" never announced
  itself: the TUI was running in a focused window the whole time. `notify()` now takes a `session`
  parameter and compares it with `app.session_id()`, so the rule can distinguish "focused, looking
  at something else" from "focused, already looking at this chat"; the five call sites
  (`permission`, `question`, `done`/`subagent_done`, `error` and the fleet's remote alert) pass it.
  `None` means "cannot tell", which notifies.
- **The popup and the sound consulted different gates**, which is what the second report —
  "I hear the sound but see no popup" — actually was. The popup was gated on `deliver` (suppression
  **and** `should_raise`), while the sound branch re-read the suppression predicate alone and never
  asked `should_raise`. With focus reporting on and the finished chat on screen, `should_raise` was
  false and the popup was correctly withheld — but the sound, which had not been asked, played
  anyway. Two functions answered one question, so they could disagree.
- **Now one decision drives both channels.** `notify()` checks suppression once and returns early,
  then calls one pure seam, `decide(focused, viewing, child, notifications, sound, viewing_alerts)`,
  which computes `attention_on = notifications || sound`, asks `should_raise` once, and turns the
  answer into the two channels with `deliver` (`popup: raise && notifications`,
  `sound: raise && sound`). The popup and the sound both read that one result, so no path can make
  them disagree. `should_raise` is
  `attention_on && !child && (viewing_alerts || !(focused == Some(true) && viewing))` and stays a
  pure function, unit-tested directly. A subagent session is silent on both channels.
- **The two settings stay independent.** `should_raise`'s `enabled` parameter is
  `notifications || sound` — "any channel is on" — **not** `notifications`. Folding `notifications`
  in there made `{"notifications": false, "sound": true}` silence everything, since `deliver` also
  applies each flag per channel; that regression was caught in review and is now pinned by
  `sound_only_configuration_still_plays_with_notifications_off`. Only turning *both* off disables
  the feature, and `docs/USAGE.md` says so.
- **`attention.viewing` decides the focused-and-viewing case**, default `"notify"`: the user asked
  twice to be told when an agent finishes, so sitting in that chat is not a reason to withhold it.
  `attention.viewing: "silent"` restores the old rule (a focused window already showing the finished
  chat stays quiet), and only that one case changes — an unfocused or unknown-focus window notifies
  either way.
- **`attention.sound: true` was inaudible.** With no `attention.sounds.<kind>` configured, the sound
  branch wrote a bare `BEL` byte. `BEL` is a compile-time terminal option and dwm's `st` ships
  `bellvolume = 0`, so the byte was swallowed: the desktop popup arrived, nothing was heard. A new
  `default_sound(kind)` resolves an unconfigured kind to the desktop's own theme
  (`done` → `complete.oga`, `error` → `dialog-error.oga`, `question`/`permission` → `message.oga`,
  `bell.oga` last) and only returns a path that exists, so a machine without the theme still reaches
  the bell. `play()` now reports whether a player started, and the bell is used only when it did
  not. Config still wins: an explicit `attention.sounds.*` is tried first, unchanged.
- **Suppression covers sound too.** `RALLY_NO_DESKTOP_NOTIFY` (and `cfg!(test)`) previously stopped
  the popup and the OSC fallback but not the sound, so a test harness driving the production event
  path could play an alert per fixture. Both the file path and the bell are now gated on the same
  predicate.

Files changed:

- `crates/rally-tui/src/attention.rs` — the unified gate (`decide`, `deliver`, the single raise
  value, the early suppression return), the `should_raise` rule taking `attention_on` and
  `viewing_alerts`, the `session` parameter, `default_sound`, and `play` returning `bool`; new tests
  `a_finished_chat_notifies_even_while_viewing_by_default`,
  `viewing_can_be_configured_to_stay_silent`, `the_popup_and_the_sound_share_one_decision` (sweeping
  all four channel combinations), `sound_only_configuration_still_plays_with_notifications_off`,
  `a_disabled_channel_does_not_enable_the_other`,
  `an_unconfigured_kind_resolves_to_a_real_sound_file_when_the_theme_exists`,
  `an_error_uses_a_different_sound_from_a_completion`, and the focus-rule tests
  (`a_focused_window_still_notifies_for_another_chat`,
  `a_focused_window_showing_the_finished_chat_stays_silent`,
  `an_unfocused_window_notifies_even_while_viewing`, `unknown_focus_notifies_even_while_viewing`).
  `disabled_notifications_never_raise` became `no_channel_enabled_never_raises`, since `enabled`
  now means "any channel on".
- `crates/rally-tui/src/config.rs` — `Config::viewing_alerts()` beside `notifications()` /
  `sound()` / `remote_notifications()`, plus the `viewing_alerts_default_to_on_and_honour_silent`
  test.
- `crates/rally-tui/src/app/mod.rs` — four call sites pass `ev.session_id()`.
- `crates/rally-tui/src/app/fleet.rs` — the remote alert passes `None` (a remote chat is never the
  session on screen), so an agent finishing on another machine notifies while you are focused on a
  local one.
- `docs/USAGE.md` — the `attention.viewing` key in the JSON block and the table, the corrected
  paragraph about focus (notifications are no longer suppressed while focused), the sentence stating
  the popup and the sound are one decision, and the sound-theme fallback with why the bell alone is
  not a reliable default.

Tests run:

- `cargo test -p rally-tui --lib` — **656 passed**, 0 failed, 5 ignored.
- `cargo test --workspace --no-fail-fast` — see the "Full workspace suite" line below.
- `cargo check --workspace --all-targets` — clean.
- Audio verified by hand: `paplay` plays `complete.oga`, `dialog-error.oga` and `message.oga`.
- End-to-end, by the human: an agent finishing on the `scraping` environment played the sound **and**
  raised the desktop popup on the laptop — cross-machine, which is the connect feature working.

Note: `wt/notify-fix` is branched from `5bad8d8` and carries only this fix. The rest of `e767c5c`
(live-only rail, SSE-follows-a-switch, the `rust-skills` audit) was deliberately left out — it
conflicts with `main` and is being ported separately.
